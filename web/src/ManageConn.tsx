// 管理此主机 → 连接，和「添加主机」（同电脑版 fr-ssh/src/host_form.rs 的主机名单那一种、
// fr-app/src/manager.rs 的连接状态卡）。名单在连接它的那台主机上：经由转接看的这台，改的是上一台名单里的
// 它，另开一条连接（openOn）发给上一台；添加是加进现在看的这台的名单。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import {
  conn_add,
  conn_checks,
  conn_collect,
  conn_disable,
  conn_removal,
  conn_save,
  conn_split,
  conn_view,
  git_label,
  git_warning,
} from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import {
  connectMs,
  connection,
  failure,
  generation,
  handshake,
  link,
  narrow,
  openOn,
  reconnect,
  switchHost,
  via,
  type Hello,
} from "./state";
import { confirm, Dialog, fail, reason } from "./ui";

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
  exists: boolean;
}
interface Saved {
  ops: unknown[];
  id: string;
  secret: "keep" | "save" | "forget" | "drop";
  unbound?: "password" | "passphrase" | null;
  reconnect: boolean;
}
interface Check {
  name: string;
  state: "wait" | "ok" | "bad" | "skip" | "note";
  text: string;
  note: string;
  raw: string;
}
type SecretStatus = "usable" | "stale" | "absent" | "unknown";

/** 名单所在的那台：连接和它的握手。 */
interface Owner {
  conn: Conn;
  hello: Hello;
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 经由转接看的这台：上一台（空的是登录的这台）和它在上一台名单里的 id。 */
function place(): { parent: string; id: string } {
  const at = via.lastIndexOf(">");
  return at < 0 ? { parent: "", id: via } : { parent: via.slice(0, at), id: via.slice(at + 1) };
}

// ---------- 测试连接 ----------

interface Listed {
  id: string;
  name: string;
  destination: string;
  jump?: string;
}

function listed(store: unknown): Listed[] {
  return (store as { servers?: Listed[] }).servers ?? [];
}

/** 经 `jump` 连要依次经过的几台的名字（从直接连的那台起）。 */
function jumpNames(store: unknown, jump: string | undefined): string[] {
  const all = listed(store);
  const names: string[] = [];
  for (let at = jump; at && names.length < all.length; ) {
    const server = all.find((one) => one.id === at);
    if (!server) break;
    names.unshift(server.name);
    at = server.jump;
  }
  return names;
}

function TestDialog(props: {
  owner: Owner;
  store: unknown;
  server: { name: string; destination: string } & Record<string, unknown>;
  secret?: string;
  noSaved?: boolean;
  saved: boolean;
  onClose: () => void;
}) {
  const [tested, setTested] = useState<object>({ running: { stage: null } });
  const [round, setRound] = useState(0);
  useEffect(() => {
    setTested({ running: { stage: null } });
    const stream = props.owner.conn.stream(
      "host.test",
      {
        server: props.server,
        ...(props.secret ? { secret: props.secret } : {}),
        ...(props.noSaved ? { no_saved: true } : {}),
      },
      (head) => {
        const stage = (head.result as { stage?: number } | undefined)?.stage;
        if (typeof stage === "number") setTested({ running: { stage } });
      },
    );
    stream.done.then(
      ({ head }) => setTested({ done: head.result }),
      (err: Error & { details?: unknown }) =>
        setTested({ failed: { message: reason(err), failure: err.details && typeof err.details === "object" ? err.details : null } }),
    );
    return () => stream.cancel();
  }, [round]);
  const checks = JSON.parse(
    conn_checks(JSON.stringify(props.store), JSON.stringify(props.server), JSON.stringify(tested), props.owner.hello.version),
  ) as Check[];
  const jumps = jumpNames(props.store, props.server.jump as string | undefined);
  let intro = props.server.destination;
  if (jumps.length > 0) intro = tf("{intro} · 经跳板机 {names}", { intro, names: jumps.join(" → ") });
  if (!props.saved) intro = tf("{intro}。按表单设置测试，不保存设置，不安装或启动 kuaid。", { intro });
  const running = "running" in tested;
  const stateText: Record<Check["state"], string> = {
    wait: t("检查中"),
    ok: t("通过"),
    bad: t("失败"),
    skip: t("未检查"),
    note: t("提示"),
  };
  return (
    <Dialog
      title={props.saved ? tf("诊断 {name}", { name: props.server.name }) : tf("测试连接 {name}", { name: props.server.name })}
      onClose={props.onClose}
      wide
    >
      <p class="mut ctintro">{intro}</p>
      <div class="ctlist">
        {checks.map((check) => (
          <div key={check.name} class={`ctrow ${check.state}`}>
            <span class="ctname">{check.name}</span>
            <span class="ctstate">{stateText[check.state]}</span>
            <span class="cttext">
              {check.text}
              {check.note && <small>{check.note}</small>}
              {check.raw && (
                <span class="ctraw">
                  <code>{check.raw}</code>
                  <button class="ib" title={t("复制")} onClick={() => copy(check.raw)}>
                    <Icon name="copy" />
                  </button>
                </span>
              )}
            </span>
          </div>
        ))}
      </div>
      <div class="dbtns">
        <button class="btn" disabled={running} onClick={() => setRound((n) => n + 1)}>
          {t("重新诊断")}
        </button>
        <button class="btn pri" onClick={props.onClose}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}

// ---------- 表单 ----------

/** 连接设置的表单（添加和修改共用）。`id` 空的是添加。 */
function ConnFormView(props: {
  owner: Owner;
  store: unknown;
  id: string;
  /** 名单改了（`state.apply` 回的） */
  onStore: (store: unknown) => void;
  /** 存好了：添加时是新的 id */
  onSaved: (saved: Saved, form: ConnForm) => void;
}) {
  const adding = !props.id;
  const view = JSON.parse(conn_view(JSON.stringify(props.store), props.id)) as ConnView;
  const [base, setBase] = useState<ConnForm>(view.form);
  const [form, setForm] = useState<ConnForm>(view.form);
  const [secret, setSecret] = useState("");
  const [forget, setForget] = useState(false);
  const [status, setStatus] = useState<SecretStatus>("absent");
  const [showKey, setShowKey] = useState(Boolean(view.form.key_file));
  const [problem, setProblem] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState<{ server: Record<string, unknown> & { name: string; destination: string }; secret: string; noSaved: boolean } | null>(null);
  const { conn } = props.owner;
  // 存着的密码、口令（读不回来，只问有没有）
  const askStatus = () => {
    if (adding) return;
    void conn.call<{ status: SecretStatus }>("host.secret.status", { host: props.id }).then(
      (got) => setStatus(got.status),
      () => setStatus("unknown"),
    );
  };
  useEffect(askStatus, [props.id]);
  const set = (change: Partial<ConnForm>) => {
    setForm((now) => ({ ...now, ...change }));
    setProblem(null);
  };
  const dirty = JSON.stringify(form) !== JSON.stringify(base) || secret !== "" || forget;
  const windows = props.owner.hello.os === "windows";
  const has = status === "usable" || status === "unknown";
  const secretHint = has && !forget ? t("留空保留原值") : t("留空则在连接时输入");
  const load = (store: unknown) => {
    const next = (JSON.parse(conn_view(JSON.stringify(store), props.id)) as ConnView).form;
    setBase(next);
    setForm(next);
    setSecret("");
    setForget(false);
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
  const storeSecret = async (saved: Saved, server: { password_auth?: boolean }) => {
    const kind = server.password_auth ? "password" : "passphrase";
    try {
      if (saved.secret === "save" || (adding && secret)) {
        await conn.call("host.secret.set", { host: saved.id, secret, kind });
      } else if (saved.secret === "forget" || saved.secret === "drop") {
        await conn.call("host.secret.delete", { host: saved.id }).catch((err) => {
          if (saved.secret === "forget") throw err;
        });
      }
    } catch (err) {
      fail(
        saved.secret === "forget"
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
      let saved: Saved;
      try {
        saved = JSON.parse(
          adding
            ? conn_add(JSON.stringify(store), JSON.stringify(form))
            : conn_save(JSON.stringify(store), JSON.stringify(base), JSON.stringify(form), secret, forget, status),
        ) as Saved;
      } catch (err) {
        setProblem(reason(err));
        return;
      }
      const server = JSON.parse(conn_collect(JSON.stringify(form))) as { password_auth?: boolean };
      if (!(await apply(saved.ops))) return;
      await storeSecret(saved, server);
      if (saved.unbound) {
        setNote(saved.unbound === "password" ? t("地址已修改，保存的密码已清除。") : t("私钥文件已修改，保存的口令已清除。"));
      }
      askStatus();
      props.onSaved(saved, form);
    } catch (err) {
      fail(reason(err));
    } finally {
      setBusy(false);
    }
  };
  const test = () => {
    let server: Record<string, unknown> & { name: string; destination: string };
    try {
      server = JSON.parse(conn_collect(JSON.stringify(form))) as typeof server;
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
  const jump = view.jumps.find((choice) => choice.id === form.jump);
  const field = (label: string, input: ComponentChildren, cls = "") => (
    <label class={`dfield ${cls}`}>
      <span>{label}</span>
      {input}
    </label>
  );
  const secretField = (label: string) => (
    <div class="cfsecret">
      {field(
        label,
        <input
          class="field"
          type="password"
          autoComplete="new-password"
          placeholder={secretHint}
          value={secret}
          onInput={(event) => {
            setSecret(event.currentTarget.value);
            setForget(false);
          }}
        />,
      )}
      {has && !forget && !adding && (
        <button class="btn sm" onClick={() => setForget(true)}>
          {t("清除")}
        </button>
      )}
    </div>
  );
  return (
    <div class="cform">
      <div class="cfrow">
        {field(
          t("主机地址"),
          <input
            class="field"
            placeholder={t("主机名、IP 或 ~/.ssh/config 中的别名")}
            value={form.address}
            onInput={(event) => address(event.currentTarget.value)}
          />,
          "cfgrow",
        )}
        {field(
          t("端口"),
          <input class="field cport" inputMode="numeric" placeholder={t("默认 22")} value={form.port} onInput={(event) => set({ port: event.currentTarget.value })} />,
        )}
      </div>
      {field(t("用户名"), <input class="field" value={form.user} onInput={(event) => set({ user: event.currentTarget.value })} />)}
      <div class="dfield">
        <span>{t("登录方式")}</span>
        <div class="seg">
          <button class={form.key ? "" : "on"} onClick={() => set({ key: false })}>
            {t("密码")}
          </button>
          <button class={form.key ? "on" : ""} onClick={() => set({ key: true })}>
            {t("密钥")}
          </button>
        </div>
      </div>
      {!form.key && secretField(t("密码"))}
      {form.key && (
        <>
          {showKey || form.key_file ? (
            field(
              t("私钥文件"),
              <input class="field mono" value={form.key_file} placeholder="~/.ssh/id_ed25519" onInput={(event) => set({ key_file: event.currentTarget.value })} />,
            )
          ) : (
            <p class="mut cfnote">
              {t("使用默认密钥和 ssh-agent。")}
              <button class="lnk" onClick={() => setShowKey(true)}>
                {t("指定私钥文件")}
              </button>
            </p>
          )}
          {secretField(t("私钥口令"))}
        </>
      )}
      <p class="mut cfnote">
        {windows ? t("密码和私钥口令存入 Windows 凭据管理器。") : t("密码和私钥口令存入 ~/.kuai 下仅本人可读的文件。")}
      </p>
      {field(t("名称"), <input class="field" placeholder={t("留空使用主机地址")} value={form.name} onInput={(event) => set({ name: event.currentTarget.value })} />)}
      <details class="cfadv" open={Boolean(form.jump || form.start_dir || form.forward_agent)}>
        <summary>{t("高级选项")}</summary>
        {field(
          t("跳板机"),
          <select class="field" value={form.jump} onChange={(event) => set({ jump: event.currentTarget.value })}>
            <option value="">{t("直接连接")}</option>
            {view.jumps.length > 0 ? (
              <optgroup label={t("已配置主机")}>
                {view.jumps.map((choice) => (
                  <option key={choice.id} value={choice.id}>
                    {choice.name} ({choice.destination})
                  </option>
                ))}
              </optgroup>
            ) : (
              <option disabled>{t("暂无可选主机")}</option>
            )}
          </select>,
        )}
        {jump && (
          <div class="dfield">
            <span>{t("连接路径")}</span>
            <p class="cfroute">
              {[...jump.via, jump.name, form.name || form.address || "?"].join(" → ")}
              <small class="mut">{t("跳板机上不安装 kuaid。")}</small>
            </p>
          </div>
        )}
        {field(t("初始目录"), <input class="field mono" placeholder={t("留空则为主目录")} value={form.start_dir} onInput={(event) => set({ start_dir: event.currentTarget.value })} />)}
        <label class="chk">
          <input type="checkbox" checked={form.forward_agent} onChange={(event) => set({ forward_agent: event.currentTarget.checked })} />
          {t("转发本机 ssh-agent（仅限受信任的主机）")}
        </label>
        <label class="chk">
          <input type="checkbox" checked={form.auto_connect} onChange={(event) => set({ auto_connect: event.currentTarget.checked })} />
          {t("启动时自动连接")}
        </label>
      </details>
      {problem && <p class="bad cfnote">{problem}</p>}
      {note && <p class="mut cfnote">{note}</p>}
      <div class="dbtns left">
        {adding ? (
          <button class="btn pri" disabled={busy} onClick={() => void save()}>
            {t("连接")}
          </button>
        ) : (
          <>
            <button class="btn pri" disabled={busy || !dirty} onClick={() => void save()}>
              {t("保存")}
            </button>
            <button class="btn" disabled={busy || !dirty} onClick={() => load(props.store)}>
              {t("放弃修改")}
            </button>
          </>
        )}
        {/* 同电脑版：添加时没有「测试连接」（还没存，名单里没有它） */}
        {!adding && (
          <button class="btn" onClick={test}>
            {t("测试连接")}
          </button>
        )}
      </div>
      {testing && (
        <TestDialog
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

/** 加进现在看的这台的名单，存好了换到新加的那台（连接时要问的照常问）。 */
export function AddHostDialog(props: { onClose: () => void }) {
  const live = connection();
  const hello = handshake();
  const [store, setStore] = useState<unknown>(null);
  useEffect(() => {
    void live?.call("state.get", {}).then(setStore, (err) => fail(reason(err)));
  }, []);
  if (!live || !hello) return null;
  return (
    <Dialog title={t("添加主机")} onClose={props.onClose} wide>
      {store ? (
        <ConnFormView
          owner={{ conn: live, hello }}
          store={store}
          id=""
          onStore={setStore}
          onSaved={(saved, form) => {
            props.onClose();
            switchHost(via ? `${via}>${saved.id}` : saved.id, form.name || form.address);
          }}
        />
      ) : (
        <p class="mut">{t("正在读取…")}</p>
      )}
    </Dialog>
  );
}

// ---------- 管理此主机 → 连接 ----------

export function ConnSection() {
  const { parent, id } = place();
  const [owner, setOwner] = useState<Owner | null>(null);
  const [store, setStore] = useState<unknown>(null);
  const [error, setError] = useState<string | null>(null);
  const [diagnose, setDiagnose] = useState(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    let opened: Conn | null = null;
    const names = new Map<string, string>();
    openOn(parent, { target: id, names }).then(
      async (got) => {
        opened = got.conn;
        if (!alive.current) return got.conn.close();
        const fetched = await got.conn.call("state.get", {});
        for (const server of (fetched as { servers?: { id: string; name: string }[] }).servers ?? []) names.set(server.id, server.name);
        setOwner(got);
        setStore(fetched);
      },
      (err) => setError(reason(err)),
    );
    return () => {
      alive.current = false;
      opened?.close();
    };
  }, []);
  const head = (
    <h2>
      {narrow.value && <Back to="/manage" />}
      {t("连接")}
    </h2>
  );
  if (error) return <div class="pg mpg">{head}<div class="empty bad">{error}</div></div>;
  if (!owner || !store) return <div class="pg mpg">{head}<div class="empty">{t("正在读取…")}</div></div>;
  const view = JSON.parse(conn_view(JSON.stringify(store), id)) as ConnView;
  if (!view.exists) return <div class="pg mpg">{head}<div class="empty">{tf("未找到主机 {id}", { id })}</div></div>;
  const apply = async (ops: unknown) => {
    try {
      setStore(await owner.conn.call("state.apply", { ops }));
      return true;
    } catch (err) {
      fail(reason(err));
      return false;
    }
  };
  const disable = async (disabled: boolean) => {
    const ops = JSON.parse(conn_disable(JSON.stringify(store), id, disabled)) as unknown[] | null;
    if (ops && (await apply(ops)) && !disabled) reconnect(true);
  };
  const remove = async () => {
    const text = JSON.parse(conn_removal(JSON.stringify(store), id)) as [string, string] | null;
    if (!text) return;
    const ok = await confirm({ title: text[0], body: text[1], action: t("移除主机"), danger: true });
    if (!ok || !(await apply([{ op: "remove_server", id }]))) return;
    switchHost(parent, "");
  };
  // 状态卡
  const phase = link.value.phase;
  const hello = handshake();
  const live = phase === "live" && !view.disabled;
  const stateText = view.disabled
    ? t("已停用")
    : live
      ? t("已连接")
      : failure.value
        ? t("连接失败")
        : phase === "connecting" || phase === "lost"
          ? t("正在连接…")
          : t("未连接");
  const took = connectMs < 1000 ? tf("连接用时 {ms} 毫秒", { ms: connectMs }) : tf("连接用时 {s} 秒", { s: (connectMs / 1000).toFixed(1) });
  const git = live && hello ? (JSON.parse(git_warning(hello.git, hello.os === "windows")) as [string, string] | null) : null;
  void generation.value;
  return (
    <div class="pg mpg mconn">
      {head}
      <div class="cgrid">
        <ConnFormView
          key={id}
          owner={owner}
          store={store}
          id={id}
          onStore={setStore}
          onSaved={(saved) => {
            if (saved.reconnect) reconnect(true);
          }}
        />
        <div class="cside">
          <div class="dcard">
            <div class="drow col">
              <span class="dmain">
                <b class="cstate">
                  <i class={`cdot ${view.disabled ? "off" : live ? "ok" : failure.value ? "bad" : "wait"}`} />
                  {stateText}
                </b>
                {live && hello && (
                  <small>
                    {tf("kuaid {version} · {git}", { version: hello.version, git: git_label(hello.git) })} · {took}
                  </small>
                )}
                {!live && !view.disabled && failure.value && <small class="bad">{failure.value}</small>}
                {view.disabled && <small>{t("主机上的终端和定时任务不受影响。")}</small>}
              </span>
              {git && (
                <div class="cgit">
                  <small class="warn">{git[0]}</small>
                  <span class="ctraw">
                    <code>{git[1]}</code>
                    <button class="ib" title={t("复制命令")} onClick={() => copy(git[1])}>
                      <Icon name="copy" />
                    </button>
                  </span>
                </div>
              )}
              <div class="dbtns left">
                {view.disabled ? (
                  <button class="btn pri" onClick={() => void disable(false)}>
                    {t("启用")}
                  </button>
                ) : (
                  <>
                    <button class="btn" onClick={() => reconnect(true)}>
                      {live ? t("重新连接") : t("连接")}
                    </button>
                    <button class="btn" onClick={() => setDiagnose(true)}>
                      {t("诊断…")}
                    </button>
                    <button class="btn" onClick={() => void disable(true)}>
                      {t("停用")}
                    </button>
                  </>
                )}
              </div>
            </div>
          </div>
          <button class="lnk cremove" onClick={() => void remove()}>
            {t("移除主机…")}
          </button>
        </div>
      </div>
      {diagnose && (
        <TestDialog
          owner={owner}
          store={store}
          server={listed(store).find((one) => one.id === id) as unknown as Record<string, unknown> & { name: string; destination: string }}
          saved
          onClose={() => setDiagnose(false)}
        />
      )}
    </div>
  );
}
