// 远程页的「添加主机」「编辑」：最上面选连接方式，下面是 SSH 的一张，或者照插件声明的字段画的一张；右边一张卡片写
// 连接路径、连到哪了。添加时改选连接方式，地址、用户名、名称、分组、备注带过去。
import { Fragment, type ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { ApiError } from "./conn";
import { form_cleared } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { pluginRow } from "./PluginDialogs";
import { PluginForm, refOf, SecretRow, sourceOf, type FormCell, type Typed } from "./PluginForm";
import { PluginMark } from "./pluginMark";
import { Chain, Gone, LackCover, Pick, groupItems, useLacks, type Mark } from "./RemoteParts";
import * as S from "./sshState";
import { call, core, generation, go, link, narrow, tick } from "./state";
import { autofocus, input, menu, reason, type MenuEntry } from "./ui";

/** 各种连接方式都有的几样：改选时带过去 */
interface Carry {
  host: string;
  user: string;
  name: string;
  group: string;
  note: string;
}

/** 各种连接方式填到一半的。 */
interface Drafts {
  carry?: Carry;
  ssh?: { form: S.HostForm; secret: string };
  plug: Record<string, S.PlugForm>;
}

/** 添加时：最上面选连接方式的一排（`busy`：连上了，不能再改选），各方式填到一半的。 */
interface Adding {
  kinds: (busy: boolean) => ComponentChildren;
  drafts: { current: Drafts };
}

export function HostFormPage(props: { id?: string; group?: string }) {
  void tick.value;
  const [way, setWay] = useState("");
  const drafts = useRef<Drafts>({ plug: {} });
  if (props.id) {
    if (!core()?.has_store()) return <div class="empty" />;
    const head = S.headOf(props.id);
    if (!head?.own) return <Gone text={tf("未找到主机 {id}", { id: props.id })} />;
    if (head.way.missing) {
      return (
        <div class="spane">
          <div class="termwrap">
            <LackCover name={head.name} way={head.way} title={tf("无法编辑 {host}", { host: head.name })} />
          </div>
        </div>
      );
    }
    return head.way.id ? <PlugForm key={props.id} way={head.way.id} id={props.id} /> : <SshForm key={props.id} id={props.id} />;
  }
  const ways = S.remoteWays();
  // 选着的插件停用了：回到 SSH
  const now = ways.some((one) => one.id === way) ? way : "";
  const kinds = (busy: boolean) =>
    ways.length > 1 && (
      <Lab label={t("连接方式|字段")}>
        <div class="rkinds" role="radiogroup" aria-label={t("连接方式|字段")}>
          {ways.map((one) => (
            <button
              key={one.id}
              type="button"
              role="radio"
              aria-checked={one.id === now}
              class={one.id === now ? "on" : ""}
              disabled={busy && one.id !== now}
              onClick={() => setWay(one.id)}
            >
              {one.id ? <PluginMark svg={one.icon} /> : <Icon name="server" />}
              {one.name}
            </button>
          ))}
        </div>
      </Lab>
    );
  const adding = { kinds, drafts };
  return now ? <PlugForm key={now} way={now} group={props.group} adding={adding} /> : <SshForm key="ssh" group={props.group} adding={adding} />;
}

// ---------- 两张表单共用的 ----------

/** 一格（同电脑版 `field`）：标题 20 高、右边可以带小按钮或一句话，下面是输入。 */
function Lab(props: { label: string; aside?: ComponentChildren; width?: number; children: ComponentChildren }) {
  return (
    <div class="lab" style={props.width ? { flex: "none", width: `${props.width}px` } : undefined}>
      <span class="flab">
        <span>{props.label}</span>
        {props.aside}
      </span>
      {props.children}
    </div>
  );
}

function Text(props: { label: string; value: string; placeholder?: string; onInput: (value: string) => void }) {
  return (
    <input class="field" aria-label={props.label} placeholder={props.placeholder} value={props.value} onInput={(event) => props.onInput(event.currentTarget.value)} />
  );
}

/** 「分组」：选一个，或者新建。 */
function GroupField(props: { value: string; groups: S.GroupChoice[]; onPick: (id: string) => void }) {
  const { value, groups, onPick } = props;
  const make = async () => {
    const name = await input({ title: t("新建分组"), placeholder: t("例如「生产」"), value: "", action: t("创建") });
    if (!name?.trim()) return;
    const made = await S.saveGroup({ id: "", name, parent: value, color: "", user: "", key: "", jump: "", route: "" }, true);
    if (made) onPick(made);
  };
  return (
    <Lab label={t("分组")} width={200}>
      <Pick
        text={groups.find((one) => one.id === value)?.path ?? t("未分组")}
        size={{ min: 250, max: 360 }}
        items={() => [...groupItems(groups, value, onPick), { sep: true }, { text: t("新建分组…"), run: () => void make() }]}
      />
    </Lab>
  );
}

/** 「跳板机」：`none` 是不选时用的（分组给的，或不经）。 */
function JumpField(props: { value: string; none: string; jumps: S.JumpChoice[]; onPick: (id: string) => void }) {
  const { value, none, jumps, onPick } = props;
  return (
    <Lab label={t("跳板机")}>
      <Pick
        text={jumps.find((one) => one.id === value)?.name ?? none}
        size={{ min: 440 }}
        items={() => [
          { text: none, on: value === "", run: () => onPick("") },
          { sep: true },
          ...(jumps.length === 0
            ? [{ text: t("暂无可选主机"), note: true } as MenuEntry]
            : [
                { text: t("SSH 主机"), head: true } as MenuEntry,
                ...jumps.map((one): MenuEntry => ({ text: one.name, tail: <span class="mjaddr">{one.address}</span>, on: value === one.id, run: () => onPick(one.id) })),
              ]),
        ]}
      />
    </Lab>
  );
}

type Step = "form" | "connecting" | "failed" | "ready";

/** 表单页：标题、左边的格子（在格子里按 Enter 是 `onEnter`）、右边的卡片（窄屏上在格子下面）；出了结果的卡片滚到看得见。 */
function Shell(props: { title: string; step: Step; card: ComponentChildren; onEnter: () => void; children: ComponentChildren }) {
  const card = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (props.step !== "form") card.current?.scrollIntoView({ block: "nearest" });
  }, [props.step]);
  const enter = (event: KeyboardEvent) => {
    const at = event.target;
    if (event.key !== "Enter" || event.isComposing || event.defaultPrevented) return;
    // 从里面弹出的对话框（从密钥来源选取）有自己的 Enter
    if (!(at instanceof HTMLInputElement) || at.type === "checkbox" || at.closest(".dim")) return;
    props.onEnter();
  };
  const side = (
    <div class="sinfo" ref={card}>
      {props.card}
    </div>
  );
  return (
    <div class="sform">
      <div class="sfwrap">
        <h2>
          {/* 返回主机页（同电脑版标题前的 ←）：添加到一半的不留 */}
          <button class="ib back2" title={t("返回")} onClick={() => go("/ssh")}>
            <Icon name="arrowL" />
          </button>
          <span title={props.title}>{props.title}</span>
        </h2>
        <div class="sfrow">
          <div class="sfm" onKeyDown={enter}>
            {props.children}
            {narrow.value && side}
          </div>
          {!narrow.value && side}
        </div>
      </div>
    </div>
  );
}

/** 卡片上连到哪了：正在连接、连接失败和原因、连上了。 */
function Progress(props: { step: Step; name: string; why?: string; done: string; stops: [string, string][]; marks: Mark[] }) {
  const { step, stops, marks } = props;
  return (
    <>
      <h4 class="sprobe">
        {step === "connecting" ? <i class="spin" /> : <i class={`sd ${step === "failed" ? "bad" : ""}`} />}
        {step === "connecting" ? tf("正在连接 {name}…", { name: props.name }) : step === "failed" ? t("连接失败") : props.done}
      </h4>
      {step === "failed" && props.why && <p class="why">{props.why}</p>}
      <Chain stops={stops} marks={step === "ready" ? stops.map(() => "done") : marks} />
    </>
  );
}

function About(props: { rows: [string, string][] }) {
  return (
    <>
      {props.rows.map(([name, value]) => (
        <div key={name} class="sikv">
          <span>{name}</span>
          <span>{value}</span>
        </div>
      ))}
    </>
  );
}

// ---------- SSH ----------

function SshForm(props: { id?: string; group?: string; adding?: Adding }) {
  void tick.value;
  const drafts = props.adding?.drafts;
  // 主机表推来以后才填（直接打开这一页时还没到）
  const ready = core()?.has_store() ?? false;
  const view = ready ? S.formView(props.id ?? "", props.group ?? "") : null;
  const [form, setForm] = useState<S.HostForm | null>(null);
  const [base, setBase] = useState<S.HostForm | null>(null);
  /** 密码、口令：填的，或写成引用的；点了「清除」是 `form_cleared()` */
  const [secret, setSecret] = useState(drafts?.current.ssh?.secret ?? "");
  /** 点「显示」读出来的：没再改就不算填过 */
  const [seen, setSeen] = useState("");
  useEffect(() => {
    if (!secret) setSeen("");
  }, [secret]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [more, setMore] = useState(false);
  // 添加：点了「连接」存下的那台（连得上才算添加，取消就移除）
  const [added, setAdded] = useState<string | null>(null);
  // 这台主机 ~/.ssh/config 里配好的主机（连接由它发起）
  const [aliases, setAliases] = useState<string[]>([]);
  /** 地址格上次有几个字：一下子多出两个以上是粘贴的（同电脑版 `address_changed`） */
  const typed = useRef(0);
  /** 存下以后等主机表推来，表单换成存下的样子（名字留空的成了地址这些，同电脑版） */
  const refill = useRef<{ id: string; was: string } | null>(null);
  /** 离开表单时收尾：添加到一半、没连上的移除（返回、取消、改选、点左边的分组都算，同电脑版 `back`） */
  const exit = useRef({ added: null as string | null, ready: false, keep: false });
  useEffect(
    () => () => {
      const now = exit.current;
      if (now.added && !now.ready && !now.keep) void S.dropHost(now.added);
    },
    [],
  );
  useEffect(() => {
    if (form || !view || (props.id && !view.form.id)) return;
    let f = view.form;
    if (drafts) {
      const { carry, ssh } = drafts.current;
      f = { ...f, ...ssh?.form };
      if (carry) f = { ...f, address: carry.host, user: carry.user, name: carry.name, group: carry.group, note: carry.note };
    }
    setForm(f);
    setBase(f);
    typed.current = [...f.address].length;
  }, [ready, view?.form.id]);
  useEffect(() => {
    const want = refill.current;
    if (!want) return;
    const got = S.formView(want.id, "")?.form;
    if (!got || JSON.stringify(got) === want.was) return;
    refill.current = null;
    setForm(got);
    setBase(got);
  });
  const round = generation.value;
  useEffect(() => {
    if (link.value.phase !== "live") return;
    void call<{ items: { name: string }[] }>("ssh.import.read", { source: "openssh" }).then(
      (got) => setAliases(got.items.map((item) => item.name)),
      () => undefined,
    );
  }, [round, link.value.phase]);
  if (!view || !form || !base) return <div class="empty" />;
  if (drafts) {
    const split = S.splitPasted(form.address);
    drafts.current.ssh = { form, secret };
    drafts.current.carry = { host: split?.host ?? form.address.trim(), user: split?.user || form.user, name: form.name, group: form.group, note: form.note };
  }
  const set = (patch: Partial<S.HostForm>) => {
    setForm((now) => now && { ...now, ...patch });
    setError("");
  };
  const hints = S.hints(form.group, form.id, form.route);
  const editing = Boolean(form.id) && !added;
  const id = added ?? form.id;
  // 存着的对这种登录方式才作数（同电脑版）
  const stored = editing && S.secrets.value.includes(id) && base.password_auth === form.password_auth;
  const dirty = editing && ((secret !== "" && secret !== seen) || JSON.stringify(form) !== JSON.stringify(base));
  // 用的那把密钥（自己选的，没选的用分组给的）设了口令才填口令（同电脑版）
  const usedKey = view.keys.find((one) => one.id === (form.key || hints.key_id));
  const locked = !form.password_auth && Boolean(usedKey?.encrypted);
  // 添加时连到哪了：它的第一个终端
  const key = added ? S.keyOf(added, 1) : "";
  const page = added ? S.termPage(key) : null;
  const pending = added ? S.opening.value[key] : undefined;
  const step: Step =
    !added
      ? "form"
      : page?.state === "connected"
        ? "ready"
        : page?.state === "connecting" || pending === null
          ? "connecting"
          : page || pending
            ? "failed"
            : "connecting";
  exit.current.added = added;
  exit.current.ready = step === "ready";
  const why = page?.state === "failed" || page?.state === "lost" ? (page.show_reason ? page.reason : "") : (pending ?? "");
  const store = async (): Promise<string | null> => {
    setBusy(true);
    const was = form.id ? JSON.stringify(S.formView(form.id, "")?.form ?? null) : "";
    // 上一次连的时候存下了、现在删空了的：清掉，不用旧的
    const forget = secret === form_cleared() || (added !== null && secret === "");
    const done = await S.saveHost({ ...form, id: added ?? form.id }, forget ? "" : secret, forget, form.id ? base : null);
    setBusy(false);
    if ("error" in done) {
      setError(done.error);
      return null;
    }
    // 添加时留着，连不上改了再连（同电脑版）
    if (form.id) {
      setSecret("");
      refill.current = { id: form.id, was };
    }
    return done.id;
  };
  // 添加：存下来去连，连不上可以改了再连
  const connect = async () => {
    const saved = await store();
    if (!saved) return;
    setAdded(saved);
    await S.probeHost(saved);
  };
  // 离开表单：回主机页，添加到一半的由卸载时移除
  const leave = () => go("/ssh");
  // 「仍然保存」：照现在填的存下，不再连
  const keep = async () => {
    const saved = await store();
    if (!saved) return;
    exit.current.keep = true;
    S.picked.value = saved;
    leave();
  };
  const save = async () => {
    const saved = await store();
    if (!saved) return;
    // 存下的就是新的基准
    setBase(form);
  };
  // 「放弃修改」：换回现在存着的（别处刚改的也在，同电脑版）
  const revert = () => {
    const now = S.formView(form.id, "")?.form ?? base;
    setForm(now);
    setBase(now);
    typed.current = [...now.address].length;
    setSecret("");
    setError("");
  };
  const enter = () => {
    if (editing) {
      if (dirty && !busy) void save();
    } else if (!busy && step !== "connecting" && step !== "ready") void connect();
  };
  const from = stored ? S.storedOf(id).refs[""] : null;
  const secretField = (label: string) => {
    const cell: FormCell = {
      id: "secret",
      label,
      kind: "secret",
      required: false,
      options: [],
      text: "",
      stored,
      from,
      placeholder: stored ? t("留空保留原值") : t("留空则在连接时输入"),
      hint: "",
    };
    return (
      <div class="pfm page">
        <SecretRow cell={cell} value={secret} refs read={() => S.showSecret(id, "")} onSeen={setSeen} onChange={setSecret} />
      </div>
    );
  };
  const pickAlias = (event: MouseEvent) => {
    menu(
      event.currentTarget as HTMLElement,
      aliases.map((name) => ({ text: name, run: () => ((typed.current = [...name].length), set({ address: name })) })),
      { max: 360 },
    );
  };
  // 地址格：粘贴进整串 `用户名@地址:端口`、`ssh -p 端口 用户名@地址` 的拆进各格；一个字一个字敲的不拆
  const typeAddress = (now: string) => {
    const count = [...now].length;
    const pasted = count >= typed.current + 2;
    typed.current = count;
    const split = pasted ? S.splitPasted(now) : null;
    if (!split) return set({ address: now });
    typed.current = [...split.host].length;
    set({ address: split.host, ...(split.user ? { user: split.user } : {}), ...(split.port ? { port: split.port } : {}) });
  };
  const jumpChoice = view.jumps.find((one) => one.id === form.jump);
  const routeName = hints.routes.find((one) => (one.value ?? "") === form.route)?.name ?? t("自动");
  // 高级选项收着时，那一行写出改过的几项（同电脑版）
  const summary = [
    jumpChoice && tf("经 {name}", { name: jumpChoice.name }),
    form.route && tf("连接路径：{route}", { route: routeName }),
    form.start_dir.trim() && tf("初始目录 {dir}", { dir: form.start_dir.trim() }),
    form.forward_agent && t("转发 ssh-agent"),
  ]
    .filter(Boolean)
    .join(t("，"));
  const detail = id ? S.detail(id) : null;
  // 右边的卡片（同电脑版 `render_card`）：连接路径；点了「连接」以后是连到哪了
  const stops = S.formStops(form);
  const legs = page?.graph[0]?.links ?? [];
  const marks = stops.map((_, at): Mark => (at === 0 || legs[at - 1] === "ok" ? "done" : legs[at - 1] === "run" ? "now" : legs[at - 1] === "bad" ? "bad" : "idle"));
  const openButton = (target: string) => (
    <div class="bs">
      <button class="btn pri" disabled={dirty} title={dirty ? t("请先保存修改") : undefined} onClick={() => S.connectHost(target)}>
        {t("打开终端")}
      </button>
    </div>
  );
  const card =
    step === "form" ? (
      <>
        <b class="sit">{t("连接路径")}</b>
        <Chain stops={stops} />
        {editing ? (
          <>
            <p class="snote">{detail?.last}</p>
            {openButton(form.id)}
          </>
        ) : (
          <>
            <p class="snote">{tf("主机、密钥和密码保存在 {home}。", { home: S.origin() })}</p>
            <b class="sit top">{t("SSH 主机|类型")}</b>
            <About
              rows={[
                [t("用途"), t("终端、文件传输、端口转发")],
                [t("常驻进程"), t("不安装")],
              ]}
            />
            <p class="snote">{t("要使用会话、Git、文件，请在主机菜单中添加主机。")}</p>
          </>
        )}
      </>
    ) : (
      <>
        <Progress step={step} name={page?.address || form.address} why={why} done={t("已连接")} stops={stops} marks={step === "failed" ? stops.map(() => "idle") : marks} />
        {step === "ready" && added && openButton(added)}
      </>
    );
  return (
    <Shell title={editing ? form.name || form.address : t("添加主机")} step={step} card={card} onEnter={enter}>
      {props.adding?.kinds(step === "ready")}
      <div class="row">
        <Lab
          label={t("主机地址")}
          aside={
            // ~/.ssh/config 里没配主机：写一句 VPS 控制台里哪一项填在这里（同电脑版）
            aliases.length > 0 ? (
              <button class="lnk fclr" onClick={pickAlias}>
                <Icon name="down" />
                {t("选择 ~/.ssh/config 中的主机")}
              </button>
            ) : (
              <span class="fhint">{t("VPS 控制台中的公网 IP")}</span>
            )
          }
        >
          <input
            class="field"
            ref={!form.id ? autofocus : undefined}
            aria-label={t("主机地址")}
            // 经跳板机连（选了的，或分组给的）：写跳板机能访问到的地址（同电脑版）
            placeholder={form.jump || hints.jump_id ? t("跳板机能访问到的地址，例如内网 IP") : t("主机名、IP 或 ~/.ssh/config 中的别名")}
            value={form.address}
            onInput={(event) => typeAddress(event.currentTarget.value)}
          />
        </Lab>
        <Lab label={t("端口")} width={96}>
          <Text label={t("端口")} placeholder={t("默认 22")} value={form.port} onInput={(port) => set({ port })} />
        </Lab>
      </div>
      <Lab label={t("用户名")}>
        <Text label={t("用户名")} placeholder={hints.user} value={form.user} onInput={(user) => set({ user })} />
      </Lab>
      <div class="lab" role="group" aria-label={t("登录方式")}>
        <span class="flab">
          <span>{t("登录方式")}</span>
        </span>
        <span class="seg">
          <button class={form.password_auth ? "on" : ""} onClick={() => set({ password_auth: true })}>
            {t("密码")}
          </button>
          <button class={form.password_auth ? "" : "on"} onClick={() => set({ password_auth: false })}>
            {t("密钥")}
          </button>
        </span>
      </div>
      {form.password_auth ? (
        secretField(t("密码"))
      ) : (
        <>
          <Lab label={t("密钥")}>
            <Pick
              text={view.keys.find((one) => one.id === form.key)?.name ?? hints.key}
              size={{ min: 260 }}
              items={() => [
                { text: hints.key, on: form.key === "", run: () => set({ key: "" }) },
                ...(view.keys.length > 0 ? [{ sep: true } as MenuEntry] : []),
                ...view.keys.map((one): MenuEntry => ({ text: one.name, on: form.key === one.id, run: () => set({ key: one.id }) })),
              ]}
            />
          </Lab>
          {locked && secretField(t("私钥口令"))}
        </>
      )}
      {/* 填密码、口令的格子摆着时，下面写一句存在哪里（同电脑版）。从密钥来源取的只存条目名称 */}
      {(form.password_auth || locked) && !(secret ? refOf(secret) : from) && <p class="sstored">{tf("密码和私钥口令保存在 {home}。", { home: S.origin() })}</p>}
      <div class="row">
        <Lab label={t("名称")}>
          <Text label={t("名称")} placeholder={t("留空使用主机地址")} value={form.name} onInput={(name) => set({ name })} />
        </Lab>
        <GroupField value={form.group} groups={view.groups} onPick={(group) => set({ group })} />
      </div>
      <div class="sadv">
        <button class="adv" aria-expanded={more} onClick={() => setMore(!more)}>
          <Icon name={more ? "down" : "right"} />
          {t("高级选项")}
        </button>
        {!more && summary && (
          <span class="sasum" title={summary}>
            {summary}
          </span>
        )}
      </div>
      {more && (
        <div class="sadvbox">
          <div class="sadvj">
            <div class="row">
              <Lab label={t("连接路径")}>
                <Pick
                  text={routeName}
                  size={{ min: 240, max: 360 }}
                  items={() => {
                    const items: MenuEntry[] = [];
                    hints.routes.forEach((choice, at) => {
                      if (at > 0 && choice.value === "direct") items.push({ sep: true });
                      items.push({ text: choice.name, desc: choice.sub || undefined, on: (choice.value ?? "") === form.route, run: () => set({ route: choice.value ?? "" }) });
                    });
                    return items;
                  }}
                />
              </Lab>
              <JumpField value={form.jump} none={hints.jump} jumps={view.jumps} onPick={(jump) => set({ jump })} />
            </div>
            {/* 选了跳板机：从发起连接的这台到目标要经过的几台（同电脑版） */}
            {jumpChoice && (
              <div class="sjline">
                <span>{t("连接路径")}</span>
                {[S.origin(), ...jumpChoice.via, jumpChoice.name].map((name, at) => (
                  <Fragment key={at}>
                    <i class="jc" title={name}>
                      {name}
                    </i>
                    <Icon name="arrowR" />
                  </Fragment>
                ))}
                <i class="jc to">{splitHost(form.address) || t("目标主机")}</i>
              </div>
            )}
          </div>
          {/* 连接后运行：一条快捷命令都没有时不摆（同电脑版） */}
          {view.snippets.length > 0 && (
            <Lab label={t("连接后运行")}>
              <Pick
                text={view.snippets.find((one) => one.id === form.run)?.name ?? t("无")}
                items={() => [
                  { text: t("无"), on: form.run === "", run: () => set({ run: "" }) },
                  { sep: true },
                  ...view.snippets.map((one): MenuEntry => ({ text: one.name, on: form.run === one.id, run: () => set({ run: one.id }) })),
                ]}
              />
            </Lab>
          )}
          <div class="row">
            <Lab label={t("初始目录")}>
              <Text label={t("初始目录")} placeholder={t("留空则为主目录")} value={form.start_dir} onInput={(start_dir) => set({ start_dir })} />
            </Lab>
            <Lab label={t("备注")}>
              <Text label={t("备注")} value={form.note} onInput={(note) => set({ note })} />
            </Lab>
          </div>
          <label class="chk">
            <input type="checkbox" checked={form.forward_agent} onChange={(event) => set({ forward_agent: event.currentTarget.checked })} />
            {tf("转发 {home} 的 ssh-agent（仅限受信任的主机）", { home: S.origin() })}
          </label>
        </div>
      )}
      {error && <div class="sferr">{error}</div>}
      {editing ? (
        <EditButtons dirty={dirty} busy={busy} onSave={() => void save()} onRevert={revert} onClose={leave} />
      ) : (
        step !== "ready" && <AddButtons step={step} busy={busy} onConnect={() => void connect()} onKeep={() => void keep()} onClose={leave} />
      )}
    </Shell>
  );
}

function EditButtons(props: { dirty: boolean; busy: boolean; onSave: () => void; onRevert: () => void; onClose: () => void; children?: ComponentChildren }) {
  return (
    <div class="bs">
      <button class="btn pri" disabled={!props.dirty || props.busy} onClick={props.onSave}>
        {t("保存")}
      </button>
      <button class="btn" disabled={!props.dirty} onClick={props.onRevert}>
        {t("放弃修改")}
      </button>
      <span class="sp" />
      {props.children}
      <button class="btn ghost" onClick={props.onClose}>
        {t("关闭")}
      </button>
    </div>
  );
}

function AddButtons(props: { step: Step; busy: boolean; testing?: boolean; onConnect: () => void; onKeep: () => void; onClose: () => void; children?: ComponentChildren }) {
  const { step, busy, testing } = props;
  const running = busy || step === "connecting";
  return (
    <div class="bs">
      <button class="btn pri" disabled={running} onClick={props.onConnect}>
        {running && !testing && <i class="spin sm" />}
        {step === "failed" ? t("重新连接") : t("连接")}
      </button>
      <button class="btn" onClick={props.onClose}>
        {t("取消")}
      </button>
      <span class="sp" />
      {step === "failed" && (
        <button class="btn ghost" title={t("保存此主机，稍后连接")} disabled={busy} onClick={props.onKeep}>
          {t("仍然保存")}
        </button>
      )}
      {props.children}
    </div>
  );
}

/** 地址格里写的主机名（去掉用户名、端口）。 */
function splitHost(address: string): string {
  return S.splitPasted(address)?.host ?? address.trim();
}

// ---------- 插件的连接方式 ----------

/** 密码类的几格换成 `to`（`when`：只换填着这个的）。 */
function withSecrets(cells: FormCell[], typed: Typed, to: string, when?: string): Typed {
  const secrets = cells.filter((cell) => cell.kind === "secret" && (when === undefined || (typed[cell.id] ?? "") === when));
  return { ...typed, ...Object.fromEntries(secrets.map((cell) => [cell.id, to])) };
}

/** 点「显示」读出来、没再改的密码（`seen`）不算填过。别的格子动过的照写着的交：地址改了，存着的那条不再作数（同电脑版 `typed`）。 */
function unseen(form: S.PlugForm, base: S.PlugForm, seen: Typed): S.PlugForm {
  const typed = { ...form.typed };
  for (const [id, text] of Object.entries(seen)) if (typed[id] === text) typed[id] = base.typed[id] ?? "";
  const same = Object.keys(typed).every((id) => typed[id] === (base.typed[id] ?? ""));
  return same ? { ...form, typed: base.typed } : form;
}

function PlugForm(props: { way: string; id?: string; group?: string; adding?: Adding }) {
  void tick.value;
  const { way } = props;
  const drafts = props.adding?.drafts;
  const ready = core()?.has_store() ?? false;
  const view = ready ? S.plugView(way, props.id ?? "", props.group ?? "") : null;
  // 分组、跳板机可选的和 SSH 的一样
  const choices = ready ? S.formView("", "") : null;
  const [form, setForm] = useState<S.PlugForm | null>(null);
  const [base, setBase] = useState<S.PlugForm | null>(null);
  /** 点「显示」读出来的那几格 */
  const [seen, setSeen] = useState<Typed>({});
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  // 添加：点了「连接」存下的那台（连得上才算添加，取消就移除）
  const [added, setAdded] = useState<string | null>(null);
  /** 「测试连接」到哪了；`text` 是插件说的一句或失败的原因 */
  const [test, setTest] = useState<{ step: Step; text: string } | null>(null);
  const testing = useRef<(() => void) | null>(null);
  const exit = useRef({ added: null as string | null, keep: false });
  const box = useRef<HTMLDivElement>(null);
  /** 存下以后等主机表推来，换成存下的样子（留空的名称成了地址这些） */
  const refill = useRef<string | null>(null);
  useLacks([view?.plugin ?? ""]);
  useEffect(
    () => () => {
      testing.current?.();
      const now = exit.current;
      if (now.added && !now.keep) void S.dropHost(now.added);
    },
    [],
  );
  useEffect(() => {
    if (form || !view) return;
    let f = view.form;
    if (drafts) {
      const { carry, plug } = drafts.current;
      const typed = { ...f.typed, ...plug[way]?.typed };
      const has = (id: string) => view.cells.some((cell) => cell.id === id && cell.kind === "text");
      if (carry && has("host")) typed.host = carry.host;
      if (carry && has("user")) typed.user = carry.user;
      f = { ...f, ...plug[way], typed, ...(carry ? { name: carry.name, group: carry.group, note: carry.note } : {}) };
    }
    setForm(f);
    setBase(f);
  }, [Boolean(view)]);
  useEffect(() => {
    if (form && !props.id && !narrow.value) box.current?.querySelector<HTMLInputElement>(".pfm input")?.focus();
  }, [Boolean(form)]);
  useEffect(() => {
    if (refill.current === null || !view || JSON.stringify(view.form) === refill.current) return;
    refill.current = null;
    setForm(view.form);
    setBase(view.form);
  });
  // 连上了：转过去
  const state = added ? S.stateOf(added) : null;
  const up = state?.state === "connected";
  exit.current.added = added;
  useEffect(() => {
    if (!added || !up) return;
    exit.current.keep = true;
    S.connectHost(added);
  }, [added, up]);
  if (!view || !form || !base || !choices) return <div class="empty" />;
  if (drafts) {
    const { carry } = drafts.current;
    drafts.current.plug[way] = form;
    drafts.current.carry = {
      host: form.typed.host ?? carry?.host ?? "",
      user: form.typed.user ?? carry?.user ?? "",
      name: form.name,
      group: form.group,
      note: form.note,
    };
  }
  const quit = () => {
    testing.current?.();
    testing.current = null;
    setTest(null);
  };
  const set = (patch: Partial<S.PlugForm>) => {
    setForm((now) => now && { ...now, ...patch });
    setError("");
    // 失败的原因留着，边看边改
    if (test && test.step !== "failed") quit();
  };
  const editing = Boolean(props.id);
  const given = editing ? unseen(form, base, seen) : form;
  const dirty = editing && JSON.stringify(given) !== JSON.stringify(base);
  const step: Step = test
    ? test.step
    : !state
      ? added && busy
        ? "connecting"
        : "form"
      : up
        ? "ready"
        : state.state === "connecting"
          ? "connecting"
          : "failed";
  const why = test ? test.text : (state?.reason ?? "");
  const store = async (): Promise<string | null> => {
    // 上一次连的时候存下了密码、现在删空了的：清掉，不用旧的
    const sent = added ? { ...form, id: added, typed: withSecrets(view.cells, form.typed, form_cleared(), "") } : given;
    const done = await S.savePlug(sent, editing ? base : null);
    if ("error" in done) {
      setError(done.error);
      return null;
    }
    return done.id;
  };
  const busily = async (run: () => Promise<void>) => {
    quit();
    setError("");
    setBusy(true);
    await run();
    setBusy(false);
  };
  const connect = () =>
    busily(async () => {
      const saved = await store();
      if (!saved) return;
      setAdded(saved);
      await S.probeHost(saved, S.remoteWays().find((one) => one.id === way)?.views[0]?.id);
    });
  const leave = () => go("/ssh");
  const keep = () =>
    busily(async () => {
      const saved = await store();
      if (!saved) return;
      exit.current.keep = true;
      S.picked.value = saved;
      leave();
    });
  const save = () =>
    busily(async () => {
      const was = JSON.stringify(view.form);
      if (!(await store())) return;
      // 存下的就是新的基准；密码存好了，格子里不留
      const now = { ...form, typed: withSecrets(view.cells, form.typed, "") };
      setForm(now);
      setBase(now);
      setSeen({});
      refill.current = was;
    });
  const revert = () => {
    quit();
    setError("");
    setForm(view.form);
    setBase(view.form);
    setSeen({});
  };
  const attempt = () => {
    quit();
    setError("");
    let run: ReturnType<typeof S.testPlug>;
    try {
      run = S.testPlug(form);
    } catch (err) {
      setError(reason(err));
      return;
    }
    testing.current = run.cancel;
    setTest({ step: "connecting", text: "" });
    const over = (step: Step, text: string) => {
      if (testing.current !== run.cancel) return;
      testing.current = null;
      setTest({ step, text });
    };
    run.done.then(
      (text) => over("ready", text),
      (err) => {
        // 问密码时点了「取消」：回到没测的样子
        if (err instanceof ApiError && err.code === "cancelled" && testing.current === run.cancel) return quit();
        over("failed", reason(err));
      },
    );
  };
  const enter = () => {
    if (editing) {
      if (dirty && !busy) void save();
    } else if (!busy && step !== "connecting") void connect();
  };
  const row = pluginRow(view.plugin);
  const about = (
    <>
      <b class="sit top">{view.name}</b>
      <About
        rows={[
          [t("用途"), view.views],
          [t("插件"), [row?.name ?? view.plugin, row?.version].filter(Boolean).join(" ")],
        ]}
      />
    </>
  );
  const stops = S.plugStops(form);
  const last = stops.length - 1;
  // 只知道通没通：直连的断在最后一段，经跳板机的不知道断在哪
  const marks = stops.map((_, at): Mark => (at === 0 ? "done" : step === "connecting" ? (at === last ? "now" : "idle") : last === 1 ? "bad" : "idle"));
  const card =
    step === "form" ? (
      <>
        <b class="sit">{t("连接路径")}</b>
        <Chain stops={stops} />
        {editing ? (
          <>
            <p class="snote">{S.detail(form.id)?.last}</p>
            <div class="bs">
              <button class="btn pri" disabled={dirty} title={dirty ? t("请先保存修改") : undefined} onClick={() => S.connectHost(form.id)}>
                {S.opensTerm(form.id) ? t("打开终端") : t("打开")}
              </button>
            </div>
          </>
        ) : (
          <p class="snote">{tf("主机和密码保存在 {home}，由它发起连接。", { home: S.origin() })}</p>
        )}
        {about}
      </>
    ) : (
      <>
        <Progress step={step} name={stops[last]?.[0] ?? view.name} why={why} done={test ? t("连接成功") : t("已连接")} stops={stops} marks={marks} />
        {test?.step === "ready" && test.text && <p class="snote">{test.text}</p>}
      </>
    );
  const tryIt = (
    <button class="btn ghost" disabled={busy || step === "connecting"} onClick={attempt}>
      {test?.step === "connecting" && <i class="spin sm" />}
      {t("测试连接")}
    </button>
  );
  return (
    <Shell title={editing ? base.name || view.name : t("添加主机")} step={step} card={card} onEnter={enter}>
      {props.adding?.kinds(false)}
      <div ref={box}>
        <PluginForm
          cells={view.cells}
          typed={form.typed}
          onChange={(typed) => set({ typed })}
          page
          refs
          source={sourceOf("connect", way, form.id || undefined)}
          read={(field) => S.showSecret(form.id, field)}
          onSeen={(field, text) => setSeen((now) => ({ ...now, [field]: text }))}
        />
      </div>
      <div class="row">
        <Lab label={t("名称")}>
          <Text label={t("名称")} placeholder={view.name_hint} value={form.name} onInput={(name) => set({ name })} />
        </Lab>
        <GroupField value={form.group} groups={choices.groups} onPick={(group) => set({ group })} />
      </div>
      {view.jump && <JumpField value={form.jump} none={S.hints(form.group, form.id, "").jump} jumps={choices.jumps} onPick={(jump) => set({ jump })} />}
      <Lab label={t("备注")}>
        <Text label={t("备注")} value={form.note} onInput={(note) => set({ note })} />
      </Lab>
      {error && <div class="sferr">{error}</div>}
      {editing ? (
        <EditButtons dirty={dirty} busy={busy} onSave={() => void save()} onRevert={revert} onClose={leave}>
          {tryIt}
        </EditButtons>
      ) : (
        <AddButtons step={step} busy={busy} testing={test?.step === "connecting"} onConnect={() => void connect()} onKeep={() => void keep()} onClose={leave}>
          {tryIt}
        </AddButtons>
      )}
    </Shell>
  );
}
