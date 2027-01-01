// 主机名单（同电脑版 fr-ui/src/roll.rs、fr-app/src/join_dialog.rs、own_conn.rs，fr-ssh/src/join_code.rs）：加入已有主机、
// 「可连接其他主机」、答复请求、本机的「连接」页、加入码。写成什么字由核心定（fr_front::roll）。
//
// 「本机」是名单所在的那台：网页登录的这台，或者经由转接看的上一台。
import { HostCode } from "./HostCode";
import { computed, signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { join_code_kind, roll_act, roll_code, roll_row, roll_save_own, roll_view } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { CardRows, FormCard, FormLine, FormNote, FormPage, PageHead, Strip, SwitchLine } from "./lay";
import { adminOnly } from "./phones";
import { Btn } from "./prefs";
import { syncStatus, useSync } from "./sync";
import { call, can, core, go, handshake, learnName, link, narrow, openOn, quietOn, switchHost, tick, via } from "./state";
import { ApiError } from "./conn";
import { attempt, autofocus, confirm, copyText, Dialog, fail, type MenuEntry, reason, say, Switch } from "./ui";
import "./roll.css";

interface RollAsk {
  machine: string;
  name: string;
  text: string;
}
export interface Roll {
  listed: boolean;
  can: boolean;
  asked: boolean;
  gone: boolean;
  others: number;
  able: string[];
  /** 「在其他主机上允许」下面那一句 */
  ask: string;
  asks: RollAsk[];
  /** 有主机的公钥等着以管理员身份写进、删掉：写成一句话，没有是空的 */
  waiting: string;
  /** 有主机和另一台的标识相同，暂停了同步：写成一句话，没有是空的 */
  twin: string;
  /** 说的是本机，能在这里换标识 */
  renew: string;
  own: {
    server: string;
    machine: string;
    name: string;
    addresses: string[];
    public: string;
    user: string;
    ssh: boolean;
    port: number;
    code: string;
    note: string;
    heirs: Heir[];
  };
}
/** 可以由新加的一台接替的 */
interface Heir {
  server: string;
  name: string;
}
interface RollRow {
  server: string;
  machine: string;
  shown: boolean;
  on: boolean;
  fixed: boolean;
  note: string;
  addresses: string[];
  heirs: Heir[];
}
interface Act {
  title: string;
  body: string;
  warn: string;
  ok: string;
  danger: boolean;
}
interface Started {
  id: string;
  code: string;
  text: string;
  user: string;
  addresses: string[];
  expires: number;
  elevate?: unknown;
}
interface Joined {
  server: string;
  name: string;
  hosts: number;
  limited?: boolean;
  elevate?: unknown;
}

/** 一份名单：它所在那台的状态和同步情况（JSON），和到那台的连接。 */
interface Where {
  store: string;
  status: string;
  call: <T>(method: string, params: object) => Promise<T>;
}

/** 网页连着的这台的名单；没读到的是 null。 */
function here(): Where | null {
  const board = core();
  const status = syncStatus();
  return board && status ? { store: board.store(), status, call } : null;
}

/** 看着登录的这台时它的名单（各页用之前叫 [`useSync`]）。 */
export const rollHere = computed<Roll | null>(() => {
  void tick.value;
  const at = here();
  return at ? (JSON.parse(roll_view(at.store, at.status)) as Roll) : null;
});

/** 看着别的主机时，登录的这台的名单：打开主机菜单时另问一次。 */
const rollFar = signal<Roll | null>(null);

/** 登录的这台的名单。 */
export const rollHome = computed<Roll | null>(() => (via ? rollFar.value : rollHere.value));

export async function loadRollHome(): Promise<void> {
  try {
    const { conn } = await quietOn("");
    try {
      const [store, status] = await Promise.all([conn.call("state.get", {}), conn.call("sync.status", {})]);
      rollFar.value = JSON.parse(roll_view(JSON.stringify(store), JSON.stringify(status))) as Roll;
    } finally {
      conn.close();
    }
  } catch {
    // 没问到、旧版的：照上次的
  }
}

const says = (at: Where, what: string, id: string, live: boolean) => JSON.parse(roll_act(at.store, at.status, what, id, live)) as Act;

async function agree(act: Act): Promise<boolean> {
  const body = [act.body, act.warn].filter(Boolean).join("\n\n");
  return confirm({ title: act.title, body, action: act.ok, danger: act.danger });
}

interface PassAsk {
  machine?: string;
  server?: string;
  state: "login" | "none";
  code?: string;
}

/** `host.pass`。要核对设备码的弹框核对；要以管理员身份写公钥的网页办不了，说一声。 */
async function pass(at: Where, ask: PassAsk): Promise<void> {
  try {
    const done = await at.call<{ elevate?: unknown }>("host.pass", { machine: "", ...ask });
    if (done.elevate) throw adminOnly();
  } catch (err) {
    const check = err instanceof ApiError && (err.details as { check?: boolean } | null)?.check;
    if (!check || ask.code) return fail(reason(err));
    const found = JSON.parse(roll_code(at.store, at.status, ask.machine ?? "", ask.server ?? "")) as [string, string];
    const [name, code] = found;
    if (!code) return fail(t("尚未收到该主机的设备码"));
    const same = await confirm({
      title: tf("核对 {name} 的设备码", { name }),
      body: `${tf("在 {name} 上打开「管理此主机 › 连接」，核对底部的设备码。与下面的不一致时，请勿允许。", { name })}\n\n${code}`,
      action: t("一致，允许"),
    });
    if (same) await pass(at, { ...ask, code });
  }
}

/** 主机菜单末尾的几项：加入、请求、答复。看着的是登录的这台才做得了的，先换过去。 */
export function rollMenu(roll: Roll | null, live: boolean): MenuEntry[] {
  if (!roll) return [];
  const home = (run: () => void) => (via ? () => switchHost("", "") : run);
  const items: MenuEntry[] = [];
  if (!roll.listed) items.push({ text: t("加入已有主机…"), disabled: !live, run: home(openJoin) });
  else if (!roll.can) items.push({ text: tf("连接其他主机…（{n} 台）", { n: roll.others }), disabled: !live, run: home(openJoin) });
  for (const ask of roll.asks) {
    items.push({
      text: tf("允许 {name} 连接其他主机…", { name: ask.name }),
      disabled: !live,
      run: home(() => {
        const at = here();
        if (at) void agree(says(at, "on", ask.machine, true)).then((yes) => (yes ? pass(at, { machine: ask.machine, state: "login" }) : undefined));
      }),
    });
  }
  return items;
}

// ---------- 提醒 ----------

/** 说过的请求（机器标识）、说过被移除了。 */
let told = new Set<string>();
let toldGone = false;

/** 登录的这台收到请求、被移除了：各说一声。挂在外壳上。 */
export function RollNotes() {
  useSync();
  const roll = via ? null : rollHere.value;
  const asks = roll?.asks ?? [];
  const key = asks.map((ask) => ask.machine).join();
  const gone = roll?.gone ?? false;
  useEffect(() => {
    if (!roll) return;
    const fresh = asks.find((ask) => !told.has(ask.machine));
    told = new Set(asks.map((ask) => ask.machine));
    if (fresh) {
      const answer = (state: "login" | "none") => () => {
        const at = here();
        if (at) void pass(at, { machine: fresh.machine, state });
      };
      say({
        text: fresh.text,
        info: true,
        sticky: true,
        actions: [
          { label: t("拒绝"), run: answer("none") },
          { label: t("允许"), run: answer("login") },
        ],
      });
    }
  }, [key, Boolean(roll)]);
  useEffect(() => {
    if (gone && !toldGone) {
      say({ text: t("此主机已从主机名单中移除"), sticky: true, action: { label: t("重新加入…"), run: openJoin } });
      // 知道了，不用再说
      void call("host.leave", {}).catch(() => undefined);
    }
    toldGone = gone;
  }, [gone]);
  return joining.value ? <JoinDialog onClose={() => (joining.value = false)} /> : null;
}

/** 「同步」页顶上：公钥等着写。以管理员身份写网页办不了，说到哪里去办。 */
export function WaitingKeys() {
  const waiting = rollHere.value?.waiting;
  const [busy, setBusy] = useState(false);
  if (!waiting) return null;
  const write = async () => {
    const done = await call<{ elevate?: unknown }>("host.keys", {});
    if (done.elevate) throw adminOnly();
  };
  return (
    <Strip icon="triangleAlert" tone="warn">
      <span class="sp">{waiting}</span>
      <Btn
        busy={busy}
        onClick={() => {
          setBusy(true);
          void attempt(write).finally(() => setBusy(false));
        }}
      >
        {t("更新公钥")}
      </Btn>
    </Strip>
  );
}

/** 「同步」页顶上：有主机和另一台的标识相同（克隆出来的系统）。说的是本机时在这里换。 */
export function TwinNote() {
  const roll = rollHere.value;
  if (!roll?.twin) return null;
  const renew = async () => {
    const at = here();
    if (at && (await agree(says(at, "renew", "", true)))) await attempt(() => call("host.renew", { run: roll.renew }));
  };
  return (
    <Strip icon="triangleAlert" tone="warn">
      <span class="sp">{roll.twin}</span>
      {roll.renew && <Btn onClick={() => void renew()}>{t("更换标识…")}</Btn>}
    </Strip>
  );
}

/** 「接替其他主机…」：重装了系统、重新加进来的，用原来那台的名称和设置。没有能接替的不显示。 */
function SucceedButton(props: { at: Where; server: string; heirs: Heir[]; onDone?: () => void }) {
  const [picked, setPicked] = useState<string | null>(null);
  if (!props.heirs.length) return null;
  const act = says(props.at, "succeed", props.server, true);
  const close = () => setPicked(null);
  const run = async () => {
    const old = picked;
    close();
    if (await attempt(() => props.at.call("host.succeed", { old, id: props.server }))) props.onDone?.();
  };
  return (
    <>
      <Btn onClick={() => setPicked(props.heirs[0].server)}>{t("接替其他主机…")}</Btn>
      {picked !== null && (
        <Dialog title={act.title} onClose={close} width={440} class="rdlg">
          <p class="rtext">{act.body}</p>
          <div class="rheirs">
            {props.heirs.map((heir) => (
              <label key={heir.server}>
                <input type="radio" name="heir" checked={picked === heir.server} onChange={() => setPicked(heir.server)} />
                <span>{heir.name}</span>
              </label>
            ))}
          </div>
          <div class="cdg-btns">
            <span class="sp" />
            <button class="btn sm" onClick={close}>
              {t("取消")}
            </button>
            <button class="btn sm pri" onClick={() => void run()}>
              {act.ok}
            </button>
          </div>
        </Dialog>
      )}
    </>
  );
}

// ---------- 加入 ----------

const joining = signal(false);

/** 打开「加入已有主机」；本机已经在名单里、不可连接其他主机的是「连接其他主机」。 */
export function openJoin(): void {
  joining.value = true;
}

type Way = "ask" | "code" | "password";
type Phase = { at: "form" } | { at: "busy"; text: string } | { at: "waiting" } | { at: "done"; joined: Joined };

function JoinDialog(props: { onClose: () => void }) {
  const first = useRef(rollHere.value).current;
  const open = Boolean(first?.listed && !first.can);
  const [way, setWay] = useState<Way>(open && first?.own.ssh ? "ask" : "code");
  const [phase, setPhase] = useState<Phase>(open && first?.asked ? { at: "waiting" } : { at: "form" });
  const [form, setForm] = useState({ code: "", address: "", user: "", password: "", name: first?.own.name ?? "" });
  const [problem, setProblem] = useState("");
  const alive = useRef(true);
  useEffect(() => () => void (alive.current = false), []);
  const roll = rollHere.value;
  const waiting = phase.at === "waiting";
  // 允许了
  useEffect(() => {
    if (waiting && roll?.can) {
      props.onClose();
      say({ text: t("已可连接其他主机"), done: true });
    }
  }, [waiting, roll?.can]);
  const set = (change: Partial<typeof form>) => {
    setProblem("");
    setForm((now) => ({ ...now, ...change }));
  };
  // `full` 整串、`short` 短码
  const kind = way === "code" ? join_code_kind(form.code) : "";
  const place = way === "password" || kind === "short";
  const ready = way === "ask" || (way === "password" ? Boolean(form.address.trim() && form.password) : kind === "full" || (kind === "short" && Boolean(form.address.trim())));
  const destination = () => {
    const address = form.address.trim();
    const user = form.user.trim();
    return user && !address.includes("@") ? `${user}@${address}` : address;
  };
  const rename = async () => {
    if (!open && form.name.trim() !== first?.own.name) await call("state.apply", { ops: [{ op: "set_label", label: form.name.trim() }] });
  };
  const joined = (done: Joined) => {
    if (done.elevate) say({ text: adminOnly().message });
    setPhase({ at: "done", joined: done });
  };
  const byPassword = async () => {
    const id = `s${Date.now()}`;
    const server = { id, name: "", destination: destination(), password_auth: true };
    await call("state.apply", { ops: [{ op: "add_server", server }] });
    let opened: Conn | null = null;
    try {
      await call("host.secret.set", { host: id, secret: form.password, kind: "password" });
      // 要核对主机密钥的照常问
      opened = (await openOn(id)).conn;
      joined(await call<Joined>("host.join", { server: id }));
    } catch (err) {
      // 没加入成：为它添加的那台不留
      await call("state.apply", { ops: [{ op: "remove_server", id }] }).catch(() => undefined);
      throw err;
    } finally {
      opened?.close();
    }
  };
  const submit = async () => {
    if (phase.at === "done") return props.onClose();
    if (phase.at !== "form" || !ready) return;
    setProblem("");
    if (way === "ask") {
      setPhase({ at: "waiting" });
      if (!(await attempt(() => call("host.ask", {})))) setPhase({ at: "form" });
      return;
    }
    setPhase({ at: "busy", text: t("正在加入…") });
    try {
      await rename();
      if (way === "password") await byPassword();
      else joined(await call<Joined>("host.join", { code: form.code, ...(kind === "short" ? { destination: destination() } : {}) }));
    } catch (err) {
      if (!alive.current) return;
      setProblem(reason(err));
      setPhase({ at: "form" });
    }
  };
  const close = () => phase.at !== "busy" && props.onClose();
  const field = (label: string, value: string, change: (text: string) => void, more: { hint?: string; secret?: boolean; first?: boolean } = {}) => {
    const props = {
      class: "field",
      ref: more.first ? autofocus : undefined,
      "aria-label": label,
      placeholder: more.hint,
      value,
      onInput: (event: { currentTarget: HTMLInputElement }) => change(event.currentTarget.value),
    };
    return <FormLine label={label}>{more.secret ? <input {...props} type="password" /> : <input {...props} />}</FormLine>;
  };
  const pick = (to: Way) => {
    setProblem("");
    setWay(to);
  };
  const able = (roll?.able ?? []).join(t("、"));
  const title = phase.at === "done" ? t("已加入") : open ? t("连接其他主机") : t("加入已有主机");
  return (
    <Dialog title={title} onClose={close} width={480} class="rdlg" changed={phase.at === "form" && Boolean(form.code || form.password)}>
      {phase.at === "busy" && (
        <div class="rwait">
          <i class="spin" />
          <b>{phase.text}</b>
        </div>
      )}
      {waiting && (
        <div class="rwait">
          <i class="spin" />
          <span>
            <b>{t("等待允许")}</b>
            <small>{able ? tf("请在 {names} 或手机上允许。", { names: able }) : t("请在其他主机或手机上允许。")}</small>
          </span>
        </div>
      )}
      {phase.at === "done" && (
        <p class="rtext">
          {phase.joined.limited
            ? tf("{name} 不可连接其他主机，无法代为允许。已向其他主机发送请求，允许后此主机即可连接。", { name: phase.joined.name })
            : tf("名单中另有 {n} 台主机。远程、插件、预设和界面设置正在同步。", { n: phase.joined.hosts })}
        </p>
      )}
      {phase.at === "form" && (
        <form
          class="rform"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          {open &&
            (["ask", "code"] as const).map((one) => (
              <button key={one} type="button" class={`rway ${way === one ? "on" : ""}`} aria-pressed={way === one} onClick={() => pick(one)}>
                <i class="radio" />
                <span>
                  <b>{one === "ask" ? t("在其他主机上允许") : t("输入加入码")}</b>
                  <small>{one === "code" ? t("在其他主机的「添加主机」中生成") : (roll?.ask ?? "")}</small>
                </span>
              </button>
            ))}
          {way === "code" && field(t("加入码"), form.code, (code) => set({ code }), { hint: t("在已有主机的「添加主机」中生成"), first: true })}
          {place && field(t("主机地址"), form.address, (address) => set({ address }), { hint: t("已有主机的地址"), first: way === "password" })}
          {place && field(t("用户名"), form.user, (user) => set({ user }), { hint: t("留空使用本机用户名") })}
          {way === "password" && field(t("密码"), form.password, (password) => set({ password }), { secret: true })}
          {!open && field(t("本机名称"), form.name, (name) => set({ name }))}
          {problem && <p class="ly-fbad">{problem}</p>}
          {!open && (
            <button type="button" class="lnk" onClick={() => pick(way === "password" ? "code" : "password")}>
              {way === "password" ? t("使用加入码") : t("使用主机密码")}
            </button>
          )}
          {/* 回车提交 */}
          <button type="submit" hidden />
        </form>
      )}
      <div class="cdg-btns">
        <span class="sp" />
        {phase.at !== "done" && (
          <button
            class="btn sm"
            disabled={phase.at === "busy"}
            onClick={() => {
              if (waiting) void attempt(() => call("host.ask", { cancel: true }));
              props.onClose();
            }}
          >
            {waiting ? t("取消请求") : t("取消")}
          </button>
        )}
        {!waiting && (
          <button class="btn sm pri" disabled={phase.at !== "done" && (phase.at !== "form" || !ready)} onClick={() => void submit()}>
            {phase.at === "done" ? t("完成") : way === "ask" ? t("发送请求") : t("加入")}
          </button>
        )}
      </div>
    </Dialog>
  );
}

// ---------- 加入码 ----------

/** 「添加主机 › 加入码」：打开就生成一个，离开时作废。`conn` 是名单所在的那台。 */
export function JoinCode(props: { conn: Conn; public: string }) {
  const { conn } = props;
  const [state, setState] = useState<{ code?: Started; error?: string; name?: string }>({});
  const [address, setAddress] = useState(props.public);
  const [used, setUsed] = useState(props.public);
  const [round, setRound] = useState(0);
  const [copied, setCopied] = useState(false);
  const [, beat] = useState(0);
  useEffect(() => {
    let id = "";
    let gone = false;
    const drop = () => id && void conn.call("host.join.cancel", { id }).catch(() => undefined);
    setState({});
    setCopied(false);
    void (async () => {
      try {
        const code = await conn.call<Started>("host.join.start", { address: used.trim() });
        id = code.id;
        if (gone || code.elevate) {
          drop();
          if (!gone) setState({ error: adminOnly().message });
          return;
        }
        setState({ code });
      } catch (err) {
        if (!gone) setState({ error: reason(err) });
      }
    })();
    const timer = window.setInterval(() => {
      beat((n) => n + 1);
      if (!id) return;
      void conn.call<{ waiting: boolean; name?: string }>("host.join.state", { id }).then(
        (now) => {
          if (gone || !now.name) return;
          window.clearInterval(timer);
          id = "";
          setState({ name: now.name });
        },
        () => undefined,
      );
    }, 1000);
    return () => {
      gone = true;
      window.clearInterval(timer);
      drop();
    };
  }, [round, used]);
  const again = () => setRound((n) => n + 1);
  const { code, error, name } = state;
  if (name) {
    return (
        <FormLine>
          <p class="rdone">
            <Icon name="circleCheck" />
            <b>{tf("{name} 已加入", { name })}</b>
          </p>
          <div class="rbtns">
            <Btn onClick={again}>{t("生成新的加入码")}</Btn>
          </div>
        </FormLine>
    );
  }
  const left = code ? Math.max(0, code.expires - Math.floor(Date.now() / 1000)) : 0;
  const time = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
  return (
    <>
      {!code && (
        <FormLine label={t("加入码")}>
          {error ? (
            <>
              <p class="ly-fbad">{error}</p>
              <div class="rbtns">
                <Btn onClick={again}>{t("重试")}</Btn>
              </div>
            </>
          ) : (
            <span class="rplain dim">{t("正在生成…")}</span>
          )}
        </FormLine>
      )}
      {code && (
        <>
          <FormLine label={t("加入码")}>
            <div class={`rcode ${left ? "" : "off"}`}>
              <b>{code.code}</b>
              <small>{left ? tf("{time} 后失效", { time }) : t("已失效")}</small>
            </div>
            <div class="rbtns">
              <Btn disabled={!left} icon={copied ? "check" : "copy"} onClick={() => void copyText(code.text).then(setCopied)}>
                {copied ? t("已复制") : t("复制")}
              </Btn>
              <Btn ghost onClick={again}>
                {t("重新生成")}
              </Btn>
            </div>
          </FormLine>
          <FormLine label={t("主机地址")}>
            <span class="rplain">{code.addresses.join(t("、"))}</span>
          </FormLine>
          <FormLine label={t("用户名")}>
            <span class="rplain">{code.user}</span>
          </FormLine>
          <FormLine>
            <FormNote>{t("在新主机的「加入已有主机」中粘贴，或手动输入以上三项。")}</FormNote>
          </FormLine>
        </>
      )}
      <FormLine label={t("公网地址")} aside={<FormNote>{t("新主机不在同一网络时填写")}</FormNote>}>
        <input
          class="field"
          aria-label={t("公网地址")}
          placeholder={tf("例如 {example}", { example: "example.com:2222" })}
          value={address}
          onInput={(event) => setAddress(event.currentTarget.value)}
          onChange={(event) => setUsed(event.currentTarget.value)}
        />
      </FormLine>
    </>
  );
}

/** 「添加主机」最上面选怎么加。 */
export function AddWays(props: { code: boolean; busy: boolean; onPick: (code: boolean) => void }) {
  return (
    <FormLine label={t("添加方式")}>
      <span class="seg" role="group" aria-label={t("添加方式")}>
        {[false, true].map((code) => (
          <button key={String(code)} type="button" class={props.code === code ? "on" : ""} aria-pressed={props.code === code} disabled={props.busy} onClick={() => props.onPick(code)}>
            {code ? t("加入码") : t("SSH 连接")}
          </button>
        ))}
      </span>
    </FormLine>
  );
}

/** 选着「加入码」的添加主机页。 */
export function CodePage(props: { conn: Conn; public: string; onPick: (code: boolean) => void; onClose: () => void }) {
  const card = (
    <FormCard>
      <h5>{t("加入后")}</h5>
      <CardRows
        rows={[
          [t("同步"), t("主机名单、远程、插件、预设和界面设置")],
          [t("连接"), t("可连接名单中的所有主机")],
        ]}
      />
    </FormCard>
  );
  return (
    <FormPage title={t("添加主机")} buttons={null} card={card} onBack={props.onClose}>
      <AddWays code busy={false} onPick={props.onPick} />
      <JoinCode conn={props.conn} public={props.public} />
    </FormPage>
  );
}

// ---------- 一台的开关 ----------

/** 名单所在那台（`conn`）的同步情况；`turn` 变了重问。 */
export function useStatusOn(conn: Conn | null, turn: unknown): string | null {
  const [status, setStatus] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(() => () => void (alive.current = false), []);
  useEffect(() => {
    if (conn) void conn.call("sync.status", {}).then((got) => alive.current && setStatus(JSON.stringify(got)), () => undefined);
  }, [conn, turn]);
  return status;
}

/** 名单里的 `id` 的「可连接其他主机」：拨了先问一句，当场生效。旧版的、插件接入的不显示。 */
export function AccessLine(props: { conn: Conn; store: unknown; id: string }) {
  const [turn, setTurn] = useState(0);
  const status = useStatusOn(props.conn, turn);
  if (!status) return null;
  const at: Where = { store: JSON.stringify(props.store), status, call: (method, params) => props.conn.call(method, params) };
  const row = JSON.parse(roll_row(at.store, status, props.id)) as RollRow | null;
  if (!row?.shown) return null;
  const flip = async (on: boolean) => {
    if (await agree(says(at, on ? "on" : "off", props.id, true))) await pass(at, { server: props.id, state: on ? "login" : "none" });
    setTurn((n) => n + 1);
  };
  return (
    <FormLine label={t("可连接其他主机")}>
      <span class="ly-fsw">
        <Switch small on={row.on} label={t("可连接其他主机")} disabled={row.fixed} onChange={(on) => void flip(on)} />
        <FormNote>{row.note}</FormNote>
        <SucceedButton at={at} server={props.id} heirs={row.heirs} onDone={() => setTurn((n) => n + 1)} />
      </span>
    </FormLine>
  );
}

/** 它自己报的地址。 */
export function MoreAddresses(props: { conn: Conn; store: unknown; id: string }) {
  const status = useStatusOn(props.conn, props.store);
  const row = status ? (JSON.parse(roll_row(JSON.stringify(props.store), status, props.id)) as RollRow | null) : null;
  return row?.addresses.length ? <FormNote>{tf("自动获取：{addresses}", { addresses: row.addresses.join(t("、")) })}</FormNote> : null;
}

/** 添加时选的，存下以后交给名单所在那台：它记着，连上了再办。 */
export function wishAccess(conn: Conn, server: string, on: boolean): void {
  if (on) void conn.call("host.pass", { machine: "", server, state: "login" }).catch((err) => fail(reason(err)));
}

/** 「移除主机…」的确认：在名单所在那台的连接上问。 */
export async function confirmRemoval(conn: Conn, id: string): Promise<boolean> {
  const [store, status] = await Promise.all([conn.call("state.get", {}), conn.call("sync.status", {})]);
  const at = { store: JSON.stringify(store), status: JSON.stringify(status), call: conn.call.bind(conn) } as Where;
  return agree(says(at, "remove", id, link.value.phase === "live"));
}

// ---------- 本机的「连接」页 ----------

/** 本机在主机名单里的那一条。 */
export function OwnConn() {
  useSync();
  const roll = rollHere.value;
  const [draft, setDraft] = useState<{ name: string; public: string } | null>(null);
  const [problem, setProblem] = useState("");
  const [help, setHelp] = useState(false);
  const back = narrow.value ? () => go("/manage") : undefined;
  if (!roll) {
    return (
      <div class="ly-form">
        <PageHead title={t("连接|标题")} onBack={back} />
        <div class="ly-fscroll">
          <div class="ly-fbody">
            <FormNote>{link.value.phase === "live" ? t("正在读取…") : t("主机未连接")}</FormNote>
          </div>
        </div>
      </div>
    );
  }
  const { own } = roll;
  const base = { name: own.name, public: own.public };
  const form = draft ?? base;
  const dirty = form.name.trim() !== base.name || form.public.trim() !== base.public;
  const set = (change: Partial<typeof base>) => {
    setProblem("");
    setDraft({ ...form, ...change });
  };
  const save = async () => {
    const at = here();
    if (!at || !dirty) return;
    let ops: unknown;
    try {
      ops = JSON.parse(roll_save_own(at.store, at.status, form.name, form.public));
    } catch (err) {
      return setProblem(reason(err));
    }
    if (await attempt(async () => learnName(await call("state.apply", { ops })))) setDraft(null);
  };
  const flip = async (on: boolean) => {
    if (on) return openJoin();
    const at = here();
    if (at && (await agree(says(at, "close", "", true)))) await attempt(() => call("host.ask", { cancel: true }));
  };
  return (
    <div class="ly-form">
      <PageHead title={t("连接|标题")} onBack={back} />
      <div class="ly-fscroll">
        <div class="ly-fbody">
          <div class="ly-fields">
            <div class="cform" onKeyDown={(event) => event.key === "Enter" && !event.isComposing && void save()}>
              <FormLine label={t("名称")}>
                <input class="field" aria-label={t("名称")} value={form.name} onInput={(event) => set({ name: event.currentTarget.value })} />
              </FormLine>
              <FormLine label={t("地址")} aside={<FormNote>{t("自动更新")}</FormNote>}>
                <span class="radrs">{own.addresses.length ? own.addresses.map((one) => <code key={one}>{one}</code>) : t("无")}</span>
              </FormLine>
              <FormLine label={t("公网地址")} aside={<FormNote>{t("其他主机不在同一网络时使用")}</FormNote>}>
                <input
                  class="field"
                  aria-label={t("公网地址")}
                  placeholder={tf("例如 {example}", { example: "example.com:2222" })}
                  value={form.public}
                  onInput={(event) => set({ public: event.currentTarget.value })}
                />
              </FormLine>
              <FormLine label={t("SSH 服务")}>
                <span class="ly-fsw">
                  {own.ssh ? (
                    <>
                      <span class="rplain">{t("已开启")}</span>
                      <FormNote>{tf("端口 {port}", { port: own.port })}</FormNote>
                    </>
                  ) : (
                    <>
                      <span class="rplain warn">{t("未开启，其他主机无法连接此主机")}</span>
                      <Btn onClick={() => setHelp(true)}>{t("开启…")}</Btn>
                    </>
                  )}
                </span>
              </FormLine>
              <HostCode />
              {roll.listed && (
                <SwitchLine label={t("可连接其他主机")} note={roll.asked ? t("等待允许") : own.note} on={roll.can} onChange={(on) => void flip(on)} />
              )}
              {problem && <p class="ly-fbad">{problem}</p>}
              <div class="cfbtns">
                <button class="btn sm pri" disabled={!dirty} onClick={() => void save()}>
                  {t("保存")}
                </button>
                <button
                  class="btn sm"
                  disabled={!dirty}
                  onClick={() => {
                    setDraft(null);
                    setProblem("");
                  }}
                >
                  {t("放弃修改")}
                </button>
              </div>
            </div>
          </div>
          <FormCard>
            <h4 class="ly-chead">{t("本机")}</h4>
            <CardRows
              rows={[
                ["Kuai", handshake()?.version ?? ""],
                ...(own.code ? [[t("设备码"), own.code] as [string, string]] : []),
                ...(roll.listed ? [[t("名单"), tf("{n} 台主机", { n: roll.others + 1 })] as [string, string]] : []),
              ]}
            />
            {!roll.listed && (
              <div class="ccard-b">
                <Btn tone="pri" onClick={openJoin}>
                  {t("加入已有主机…")}
                </Btn>
              </div>
            )}
            {own.heirs.length > 0 && (
              <div class="ccard-b">
                <SucceedButton at={here()!} server={own.server} heirs={own.heirs} />
              </div>
            )}
          </FormCard>
        </div>
      </div>
      {help && <SshHelp onClose={() => setHelp(false)} />}
    </div>
  );
}

const WINDOWS_SSH = "Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0\nSet-Service sshd -StartupType Automatic\nStart-Service sshd";
const LINUX_SSH = "sudo systemctl enable --now sshd || sudo systemctl enable --now ssh";

/** 怎么开 SSH 服务：给命令，用户自己以管理员身份运行。 */
function SshHelp(props: { onClose: () => void }) {
  const windows = handshake()?.os === "windows";
  const command = windows ? WINDOWS_SSH : LINUX_SSH;
  return (
    <Dialog title={t("开启 SSH 服务")} onClose={props.onClose} width={560} class="rdlg">
      <p class="rtext">{windows ? t("在管理员 PowerShell 中运行：") : t("安装 openssh-server 后，在终端中运行：")}</p>
      <code class="ccmd rcmd">{command}</code>
      <div class="cdg-btns">
        <span class="sp" />
        <button class="btn sm" onClick={props.onClose}>
          {t("关闭")}
        </button>
        <button class="btn sm pri" onClick={() => void copyText(command).then(props.onClose)}>
          {t("复制命令")}
        </button>
      </div>
    </Dialog>
  );
}

/** 「退出主机名单…」（登录的这台，左栏最下面）。 */
export function LeaveButton() {
  useSync();
  const roll = rollHere.value;
  if (via || !can("sync") || !roll?.listed) return null;
  const leave = async () => {
    const at = here();
    if (at && (await agree(says(at, "leave", "", true)))) await attempt(() => call("host.leave", {}));
  };
  return (
    <div class="mside-foot">
      <button class="btn sm ghost dgr" onClick={() => void leave()}>
        {t("退出主机名单…")}
      </button>
    </div>
  );
}
