// 管理此主机 → 连接，和「添加主机」（同电脑版 fr-ssh/src/host_form.rs 的主机名单那一种、
// fr-app/src/manager.rs 的连接状态卡）。名单在连接它的那台主机上：经由转接看的这台，改的是上一台名单里的
// 它，另开一条连接（openOn）发给上一台；添加是加进现在看的这台的名单。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import {
  conn_add,
  conn_card,
  conn_checks,
  conn_collect,
  conn_disable,
  conn_removal,
  conn_report,
  conn_save,
  conn_split,
  conn_summary,
  conn_view,
} from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import {
  account,
  connectMs,
  connection,
  core,
  failure,
  handshake,
  held,
  link,
  narrow,
  openOn,
  reconnect,
  switchHost,
  via,
  viaName,
  type Hello,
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
  exists: boolean;
}
interface Saved {
  ops: unknown[];
  id: string;
  secret: "keep" | "save" | "forget" | "drop";
  unbound?: "password" | "passphrase" | null;
  reconnect: boolean;
}
interface CheckRow {
  name: string;
  state: "wait" | "ok" | "bad" | "skip" | "note";
  text: string;
  note: string;
  raw: string;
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
type SecretStatus = "usable" | "stale" | "absent" | "unknown";
type ServerJson = Record<string, unknown> & { name: string; destination: string };

/** 名单所在的那台：连接、它的握手、名字（null 是登录的这台，同电脑版的「本机」）。 */
interface Owner {
  conn: Conn;
  hello: Hello;
  name: string | null;
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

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

// ---------- 诊断、测试连接（同电脑版 fr-ui/src/diagnose.rs） ----------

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

/** 复制出去的开头：版本、系统、诊断时间（`2026-12-18 10:00:00 +08:00`）。 */
function reportHead(at: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  const off = -at.getTimezoneOffset();
  const zone = `${off < 0 ? "-" : "+"}${two(Math.floor(Math.abs(off) / 60))}:${two(Math.abs(off) % 60)}`;
  const time = `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}:${two(at.getMinutes())}:${two(at.getSeconds())} ${zone}`;
  return `Kuai ${__VERSION__}（${navigator.platform}）\n${tf("诊断时间 {time}", { time })}\n`;
}

const STEP_ICON: Record<CheckRow["state"], string> = { wait: "loader", ok: "circleCheck", bad: "circleX", skip: "circleMinus", note: "info" };

/**
 * 诊断已保存的主机（`saved`：照平常那条路真的连一次，连上了主机也就连上了），或表单里的「测试连接」
 * （`host.test`：只登录一次，不保存、不安装 kuaid）。
 */
function DiagnoseDialog(props: {
  owner: Owner;
  store: unknown;
  server: ServerJson;
  saved: boolean;
  secret?: string;
  noSaved?: boolean;
  onClose: () => void;
}) {
  const [tested, setTested] = useState<object>({ running: { stage: null } });
  const [round, setRound] = useState(0);
  const [at, setAt] = useState(() => new Date());
  const [hide, setHide] = useState(true);
  const [preview, setPreview] = useState(false);
  useEffect(() => {
    setTested({ running: { stage: null } });
    setAt(new Date());
    const failed = (err: unknown) => {
      const details = (err as { details?: unknown }).details;
      const failure = details && typeof details === "object" ? details : null;
      // 没有登录阶段的细节：登录上以后才出的错（同电脑版 Fault::After），只对真的连有意义
      setTested({ failed: { message: reason(err), failure, after: props.saved && !failure } });
    };
    if (props.saved) {
      let alive = true;
      let opened: Conn | null = null;
      openOn(via).then(
        (got) => {
          opened = got.conn;
          if (!alive) return;
          const hello = got.hello as Hello & { daemon?: boolean };
          setTested({ connected: { version: hello.version, git: hello.git, windows: hello.os === "windows", daemon: Boolean(hello.daemon) } });
          got.conn.close();
          // 连上了：这一页的连接也接回来
          if (link.value.phase !== "live") reconnect();
        },
        (err) => alive && failed(err),
      );
      return () => {
        alive = false;
        opened?.close();
      };
    }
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
    stream.done.then(({ head }) => setTested({ done: head.result }), failed);
    return () => stream.cancel();
  }, [round]);
  const store = JSON.stringify(props.store);
  const server = JSON.stringify(props.server);
  const state = JSON.stringify(tested);
  const checks = JSON.parse(conn_checks(store, server, state, props.owner.hello.version)) as CheckRow[];
  const jumps = jumpNames(props.store, props.server.jump as string | undefined);
  let intro = props.server.destination;
  if (jumps.length > 0) intro = tf("{intro} · 经跳板机 {names}", { intro, names: jumps.join(" → ") });
  if (!props.saved) intro = tf("{intro}。按表单设置测试，不保存设置，不安装或启动 kuaid。", { intro });
  const running = "running" in tested;
  const report = () => {
    const errors = props.saved && failure.value ? [`${props.server.name}  ${failure.value}`] : [];
    return conn_report(store, server, state, props.owner.hello.version, reportHead(at), JSON.stringify(errors), hide, props.owner.hello.home);
  };
  return (
    <Dialog
      title={props.saved ? tf("诊断 {name}", { name: props.server.name }) : tf("测试连接 {name}", { name: props.server.name })}
      onClose={props.onClose}
      width={680}
      class="mdlg cdiag"
    >
      <p class="cdg-intro">{intro}</p>
      {preview ? (
        <div class="cdg-report">
          {report()
            .split("\n")
            .map((line, index) => (
              <div key={index}>{line || " "}</div>
            ))}
        </div>
      ) : (
        <div class="cdg-steps">
          {checks.map((check) => (
            <div key={check.name} class={`cdg-row ${check.state}`}>
              <span class="cdg-ic">
                <Icon name={STEP_ICON[check.state]} />
              </span>
              <span class="cdg-name">{check.name}</span>
              <span class="cdg-text">
                <span class="cdg-t">{check.text}</span>
                {check.note && <small>{check.note}</small>}
                {check.raw && <code>{check.raw}</code>}
              </span>
            </div>
          ))}
        </div>
      )}
      <div class="cdg-hide">
        <Check label={t("复制时隐藏主机地址和用户名")} on={hide} onChange={setHide} />
        <small>{t("密码、口令和令牌不会复制。")}</small>
      </div>
      <div>
        <button class="btn xs cgh" onClick={() => setPreview(!preview)}>
          <Icon name={preview ? "down" : "right"} />
          {preview ? t("返回检查结果") : t("预览复制内容")}
        </button>
      </div>
      <div class="cdg-btns">
        <button class="btn sm" disabled={running} onClick={() => setRound((n) => n + 1)}>
          <Icon name="refresh" />
          {t("重新诊断")}
        </button>
        <span class="sp" />
        <button class="btn sm" onClick={props.onClose}>
          {t("关闭")}
        </button>
        <button
          class="btn sm pri"
          disabled={running}
          onClick={() => {
            copy(report());
            props.onClose();
          }}
        >
          <Icon name="copy" />
          {t("复制诊断信息")}
        </button>
      </div>
    </Dialog>
  );
}

// ---------- 表单 ----------

/** 一格：上面是名字（右边可以带个小按钮、一句话），下面是填的地方（同电脑版 host_form `field`）。 */
function Field(props: { label: string; aside?: ComponentChildren; class?: string; children: ComponentChildren }) {
  return (
    <div class={`cfield ${props.class ?? ""}`}>
      <div class="cflab">
        <span>{props.label}</span>
        {props.aside}
      </div>
      {props.children}
    </div>
  );
}

/** 密码、口令：可以点眼睛看填的是什么（同电脑版 `mask_toggle`）。 */
function SecretInput(props: { value: string; placeholder: string; onInput: (value: string) => void }) {
  const [shown, setShown] = useState(false);
  return (
    <div class="csecret">
      <input
        class="field"
        type={(shown ? "text" : "password") as "text"}
        autoComplete="new-password"
        placeholder={props.placeholder}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
      <button class="ib xs" tabIndex={-1} onClick={() => setShown(!shown)}>
        <Icon name={shown ? "eyeOff" : "eye"} />
      </button>
    </div>
  );
}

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

/** 连接设置的表单（添加和修改共用）。`id` 空的是添加。 */
function ConnFormView(props: {
  owner: Owner;
  store: unknown;
  id: string;
  /** 名单改了（`state.apply` 回的） */
  onStore: (store: unknown) => void;
  /** 存好了：添加时是新的 id */
  onSaved: (saved: Saved, form: ConnForm) => void;
  /** 添加时的「取消」 */
  onCancel?: () => void;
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
    if (!kept) return { ...fresh, ...flags };
    const touched = JSON.stringify(kept.form) !== JSON.stringify(kept.base) || kept.password || kept.passphrase || kept.forget;
    return touched ? kept : { ...fresh, keyOpen: kept.keyOpen, advanced: kept.advanced };
  };
  const [draft, setDraft] = useState<Draft>(initial);
  const { base, form, password, passphrase, forget, keyOpen, advanced } = draft;
  const [status, setStatus] = useState<SecretStatus>("absent");
  const [problem, setProblem] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState<{ server: ServerJson; secret: string; noSaved: boolean } | null>(null);
  const { conn } = props.owner;
  useEffect(() => {
    if (key !== null) drafts.set(key, draft);
  }, [draft]);
  const patch = (change: Partial<Draft>) => setDraft((now) => ({ ...now, ...change }));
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
    setDraft((now) => ({ ...now, form: { ...now.form, ...change } }));
    setProblem(null);
  };
  // 这次填的是哪一格：密码登录是密码，密钥登录是口令
  const secret = form.key ? passphrase : password;
  const dirty = JSON.stringify(form) !== JSON.stringify(base) || secret !== "" || forget;
  const windows = props.owner.hello.os === "windows";
  // 存着可用的，而且是给现在这种登录方式的：可以「清除」，留空保留原值（同电脑版 secret_field）
  const kept = (keyAuth: boolean) => !adding && status === "usable" && base.key === keyAuth && !forget;
  const hint = (keyAuth: boolean) => (kept(keyAuth) ? t("留空保留原值") : t("留空则在连接时输入"));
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
  const secretField = (label: string, keyAuth: boolean) => (
    <Field
      label={label}
      aside={
        kept(keyAuth) && (
          <button class="btn xs cgh" onClick={() => patch({ forget: true })}>
            {t("清除")}
          </button>
        )
      }
    >
      <SecretInput
        value={keyAuth ? passphrase : password}
        placeholder={hint(keyAuth)}
        onInput={(value) => {
          patch(keyAuth ? { passphrase: value } : { password: value });
          setProblem(null);
        }}
      />
    </Field>
  );
  // 填密码、口令的格子摆着时，下面写一句存在哪里
  const typing = !form.key || keyOpen || form.key_file.trim() !== "";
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
      {!form.key && secretField(t("密码"), false)}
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
          {secretField(t("私钥口令"), true)}
        </>
      )}
      {typing && <p class="cstored">{stored}</p>}
      <Field label={t("名称")}>
        <input class="field" placeholder={t("留空使用主机地址")} value={form.name} onInput={(event) => set({ name: event.currentTarget.value })} />
      </Field>
      <div class="cadv-h">
        <button class="btn sm cgh" onClick={() => patch({ advanced: !advanced })}>
          <Icon name={advanced ? "down" : "right"} />
          {t("高级选项")}
        </button>
        {summary && (
          <span class="cadv-sum" title={summary}>
            {summary}
          </span>
        )}
      </div>
      {advanced && (
        <div class="cadv">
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
        </div>
      )}
      {problem && <p class="cproblem">{problem}</p>}
      {note && <p class="cnote">{note}</p>}
      <div class="cfbtns">
        {adding ? (
          <>
            <button class="btn pri" disabled={busy} onClick={() => void save()}>
              {busy && <span class="cspin" />}
              {t("连接")}
            </button>
            <button class="btn" onClick={props.onCancel}>
              {t("取消")}
            </button>
          </>
        ) : (
          <>
            <button class="btn pri" disabled={busy || !dirty} onClick={() => void save()}>
              {t("保存")}
            </button>
            <button class="btn" disabled={busy || !dirty} onClick={() => load(props.store)}>
              {t("放弃修改")}
            </button>
            <span class="sp" />
            <button class="btn cgh" onClick={test}>
              {t("测试连接")}
            </button>
          </>
        )}
      </div>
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
    <Dialog title={t("添加主机")} onClose={props.onClose} class="mdlg cadd">
      {store ? (
        <ConnFormView
          owner={{ conn: live, hello, name: via ? viaName() : null }}
          store={store}
          id=""
          onStore={setStore}
          onCancel={props.onClose}
          onSaved={(saved, form) => {
            props.onClose();
            switchHost(via ? `${via}>${saved.id}` : saved.id, form.name || form.address);
          }}
        />
      ) : (
        <p class="cmut">{t("正在读取…")}</p>
      )}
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
        for (const server of (fetched as { servers?: { id: string; name: string }[] }).servers ?? []) names.set(server.id, server.name);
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
  const view = JSON.parse(conn_view(JSON.stringify(store), id)) as ConnView;
  if (!view.exists)
    return (
      <div class="pg mpg mconn">
        {head}
        <p class="cmut">{tf("未找到主机 {id}", { id })}</p>
      </div>
    );
  const apply = async (ops: unknown) => {
    try {
      setStore(await owner.conn.call("state.apply", { ops }));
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
                  <button class="btn sm cgh" onClick={() => void disable(id, true)}>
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
          server={listed(store).find((one) => one.id === id) as unknown as ServerJson}
          saved
          onClose={() => setDiagnose(false)}
        />
      )}
    </div>
  );
}
