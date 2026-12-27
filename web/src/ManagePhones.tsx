// 设置 → 手机（同电脑版 fr-app/src/phones.rs）：已添加的手机、手机连接此主机的地址、
// 跳板机、「添加手机…」。逻辑在 phones.ts。
import { useEffect, useRef, useState } from "preact/hooks";
import { pair_qr, pair_temp_key } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import {
  RUNNING,
  TTL,
  accountText,
  addressOf,
  checkHome,
  checkJump,
  jumpCall,
  jumpChoices,
  jumperOf,
  parseAddress,
  passedText,
  removeHere,
  resolveAll,
  sameJump,
  saveAddress,
  saveJump,
  savedAddress,
  savedJump,
  startPair,
  type Address,
  type HomeCheck,
  type JumpChoice,
  type JumpSetting,
  type Jumper,
  type PairState,
  type Phone,
  type Spot,
} from "./phones";
import { Acts, Btn, Card, Lead, Line, Nothing, PrefPage, Section, Words } from "./prefs";
import { closePeers, wire } from "./sshWire";
import { call, generation, go, handshake, hostLabel, hostName, link, servers, tick, via } from "./state";
import { confirm, Dialog, fail, input, reason } from "./ui";

/** 一部手机：登记在哪几台（这台、跳板机）。 */
interface PhoneRow {
  name: string;
  key: string;
  hosts: { name: string; jump: boolean }[];
}

/** 设置里的「手机」页（同电脑版设置页的 `phones`）。 */
export function PhonesSection() {
  void tick.value;
  const live = link.value.phase === "live";
  const [phones, setPhones] = useState<PhoneRow[] | null>(null);
  const [removing, setRemoving] = useState<string[]>([]);
  const [home, setHome] = useState<HomeCheck>(RUNNING);
  const [round, setRound] = useState(0);
  const [dialog, setDialog] = useState<"add" | "address" | "jump" | null>(null);
  const jumper = jumperOf(savedJump());
  const me = hostName();

  // 已添加的手机：这台和跳板机上的，按公钥合并
  useEffect(() => {
    if (!live) return;
    let alive = true;
    void (async () => {
      const rows = new Map<string, PhoneRow>();
      const add = (list: Phone[], name: string, jump: boolean) => {
        for (const phone of list) {
          const row = rows.get(phone.key) ?? { name: phone.name, key: phone.key, hosts: [] };
          row.hosts.push({ name, jump });
          rows.set(phone.key, row);
        }
      };
      add(await call<Phone[]>("phone.list", {}).catch(() => []), me, false);
      if (jumper) add(await jumpCall.phones(jumper).catch(() => []), jumper.name, true);
      if (alive) setPhones([...rows.values()]);
    })();
    return () => {
      alive = false;
    };
  }, [live, generation.value, round]);

  // 手机连这台的地址：检查一遍（跳板机检查过能用才经它试连）
  useEffect(() => {
    if (!live) return;
    let alive = true;
    setHome(RUNNING);
    void (async () => {
      const usable = jumper && (await checkJump(jumper)).ok ? jumper : null;
      const checked = await checkHome(usable);
      if (alive) setHome(checked);
    })();
    return () => {
      alive = false;
    };
  }, [live, generation.value, round]);

  // 跳板机另开的连接：离开这一页关掉
  useEffect(() => () => closePeers(), []);

  const remove = async (row: PhoneRow) => {
    const ok = await confirm({
      title: tf("移除 {name}？", { name: row.name }),
      body: t("此手机将无法再访问此主机和经它连接的主机。"),
      action: t("移除"),
      danger: true,
    });
    if (!ok) return;
    setRemoving((now) => [...now, row.key]);
    const errors: string[] = [];
    for (const host of row.hosts) {
      try {
        if (host.jump && jumper) await jumpCall.remove(jumper, row.key);
        else if (!host.jump) await removeHere(row.key);
      } catch (err) {
        errors.push(`${host.name}：${reason(err)}`);
      }
    }
    setRemoving((now) => now.filter((key) => key !== row.key));
    if (errors.length > 0) fail(tf("移除未完成：{why}", { why: errors.join(t("；")) }));
    setRound((n) => n + 1);
  };

  const rename = async () => {
    const label = await input({ title: t("此主机名称"), placeholder: t("留空时使用计算机名"), value: hostLabel.value, action: t("保存"), width: 420 });
    if (label === null) return;
    try {
      await call("state.apply", { ops: [{ op: "set_label", label }] });
    } catch (err) {
      fail(reason(err));
    }
  };

  const configured = savedAddress();
  const title = home.address ? accountText(home) : configured || t("自动选择");
  const passed = passedText(home, jumper?.name ?? null);
  const jumpHint = jumper
    ? `${savedJump()?.address || jumper.destination} · ${t("手机不在同一网络时经它连接")}`
    : t("手机仅在与此主机同一网络时可连接");
  const closed = () => {
    setDialog(null);
    setRound((n) => n + 1);
  };
  return (
    <PrefPage title={t("手机")} back="/settings" class="mphones">
      <Lead>{t("手机经此主机访问全部主机；此主机关机或睡眠时无法访问。")}</Lead>
      <Section>
        <Card>
          {phones === null || phones.length === 0 ? (
            <Nothing>{phones === null ? t("正在读取…") : t("暂无手机")}</Nothing>
          ) : (
            phones.map((row) => (
              <div key={row.key} class="pf-line ph-one">
                <Icon name="phone" />
                <Words title={row.name} small={row.hosts.map((host) => host.name).join(t("、"))} />
                <Btn busy={removing.includes(row.key)} disabled={removing.includes(row.key)} onClick={() => void remove(row)}>
                  {t("移除…")}
                </Btn>
              </div>
            ))
          )}
        </Card>
      </Section>
      <Acts>
        <Btn icon="plus" tone="pri" disabled={!live} onClick={() => setDialog("add")}>
          {t("添加手机…")}
        </Btn>
      </Acts>
      {!via && (
        <Section>
          <Card>
            <Line title={`${t("此主机名称")} · ${me}`} note={t("显示在手机、网页、通知和其他主机上")}>
              <Btn disabled={!live} onClick={() => void rename()}>
                {t("更改…")}
              </Btn>
            </Line>
          </Card>
        </Section>
      )}
      <Section title={t("手机连接此主机的地址")}>
        <Card>
          <Line
            title={title}
            tone={home.state === "bad" ? "bad" : undefined}
            note={
              home.state === "running" ? (
                <span class="ph-now">
                  <i class="spin" />
                  {t("正在检查…")}
                </span>
              ) : home.state === "bad" ? (
                home.why
              ) : configured ? (
                passed
              ) : (
                `${t("自动选择")} · ${passed}`
              )
            }
          >
            <Btn disabled={!live} onClick={() => setDialog("address")}>
              {t("更改…")}
            </Btn>
          </Line>
          <Line title={jumper ? `${t("跳板机")} · ${jumper.name}` : t("跳板机")} note={jumpHint}>
            <Btn disabled={!live} onClick={() => setDialog("jump")}>
              {jumper ? t("更改…") : t("设置…")}
            </Btn>
          </Line>
        </Card>
      </Section>
      {dialog === "add" && <AddPhone onClose={closed} />}
      {dialog === "address" && <AddressDialog onClose={closed} />}
      {dialog === "jump" && <JumpDialog onClose={closed} />}
    </PrefPage>
  );
}

// ---------- 手机连接此主机的地址 ----------

function AddressDialog(props: { onClose: () => void }) {
  const saved = savedAddress();
  const [spots, setSpots] = useState<Spot[] | null>(null);
  const [picked, setPicked] = useState<string>(saved ? "listed:" + saved : "auto");
  const [typed, setTyped] = useState("");
  useEffect(() => {
    void call<{ local: Spot[] }>("pair.addresses", { local: true }).then(
      (reply) => {
        setSpots(reply.local);
        // 存的不在列出来的里面：是「其他地址」
        const listed = reply.local.some((spot) => addressOf(spot.host, spot.port).with_port === saved);
        if (saved && !listed) {
          setPicked("other");
          setTyped(saved);
        }
      },
      () => setSpots([]),
    );
  }, []);
  const typedAddress = parseAddress(typed);
  const malformed = picked === "other" && typed.trim() !== "" && !typedAddress;
  const value = picked === "auto" ? "" : picked === "other" ? (typedAddress?.with_port ?? null) : picked.slice("listed:".length);
  const save = () => {
    if (value === null) return;
    saveAddress(value);
    props.onClose();
  };
  const option = (key: string, text: string, note?: string) => (
    <label key={key} class={`ph-opt ${picked === key ? "on" : ""}`}>
      <input type="radio" name="paddr" checked={picked === key} onChange={() => setPicked(key)} />
      <span>{text}</span>
      {note && <small>{note}</small>}
    </label>
  );
  return (
    <Dialog title={t("手机连接此主机的地址")} onClose={props.onClose}>
      <div class="ph-opts">
        {option("auto", t("自动选择"))}
        {spots === null ? (
          <div class="ph-opt mut">
            <i class="spin" />
            {t("正在读取…")}
          </div>
        ) : (
          spots.map((spot) => {
            const address = addressOf(spot.host, spot.port);
            return option("listed:" + address.with_port, address.shown, spot.name);
          })
        )}
        {option("other", t("其他地址"))}
        {picked === "other" && (
          <input class="field" value={typed} placeholder={t("地址:端口")} autoFocus onInput={(event) => setTyped(event.currentTarget.value)} />
        )}
        {malformed && <small class="bad">{t("地址须为 主机:端口")}</small>}
      </div>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={value === null} onClick={save}>
          {t("保存")}
        </button>
      </div>
    </Dialog>
  );
}

// ---------- 跳板机 ----------

interface Choice extends JumpChoice {
  /** 解析出来的地址；还在解析是 undefined，解析不了是 null */
  address?: Address | null;
  private: boolean;
}

/** `inAdd`：从「添加手机」里打开的（不给「添加 SSH 主机…」：要离开这一页）。 */
function JumpDialog(props: { onClose: () => void; inAdd?: boolean }) {
  const current = savedJump();
  const [choices, setChoices] = useState<Choice[]>(() => jumpChoices().map((choice) => ({ ...choice, private: false })));
  const [picked, setPicked] = useState<JumpSetting | null>(current);
  const [typed, setTyped] = useState(current?.address ?? "");
  /** 检查结果：undefined 正在检查；ok 时是账户 */
  const [check, setCheck] = useState<{ ok: true; user: string } | { ok: false; why: string } | undefined | null>(current ? { ok: true, user: "" } : null);
  const asked = useRef(0);
  // 各台的地址：这台主机的常驻进程解析
  useEffect(() => {
    void resolveAll(choices.map((choice) => choice.destination)).then(
      (resolved) => {
        const next = choices.map((choice, index) => {
          const got = resolved[index];
          return { ...choice, address: got ? addressOf(got.host, got.port) : null, private: got?.private ?? false };
        });
        // 公网的排前面：一般选它
        next.sort((a, b) => Number(a.private) - Number(b.private));
        setChoices(next);
      },
      () => setChoices((now) => now.map((choice) => ({ ...choice, address: null }))),
    );
  }, []);
  const pick = (choice: Choice) => {
    setPicked(choice.jump);
    // 填上它的地址（内网地址不填，等人填端口转发后的）
    setTyped(choice.address && !choice.private ? choice.address.shown : "");
    const jumper = jumperOf(choice.jump);
    if (!jumper) return;
    const ask = ++asked.current;
    setCheck(undefined);
    void checkJump(jumper).then((result) => ask === asked.current && setCheck(result));
  };
  const chosen = choices.find((choice) => sameJump(choice.jump, picked));
  const pickedPrivate = chosen?.private ?? false;
  const text = typed.trim();
  const typedAddress = parseAddress(text);
  const typedOk = text === "" || typedAddress !== null;
  // 填的是内网 IP：手机在外面连不到（经 VPN 的可以，只提醒）
  const typedPrivate = Boolean(typedAddress && /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|127\.|169\.254\.|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.)/.test(typedAddress.host));
  const ok = Boolean(chosen) && typedOk && check?.ok === true && !(pickedPrivate && text === "");
  const save = () => {
    if (!picked || !ok) return;
    // 填的就是它的地址：存成空的（同它的地址）
    const address = chosen?.address && chosen.address.shown === text ? "" : text;
    saveJump({ ...picked, address });
    props.onClose();
  };
  return (
    <Dialog title={current ? t("更改跳板机") : t("设置跳板机")} onClose={props.onClose}>
      <p class="ph-note">{t("手机不在同一网络时经跳板机连接此主机。")}</p>
      <div class="ph-jumps">
        {choices.length === 0 && <div class="ph-opt mut">{t("暂无主机")}</div>}
        {choices.map((choice) => {
          const on = sameJump(choice.jump, picked);
          const tag =
            choice.address === undefined
              ? choice.kind
              : choice.address === null
                ? choice.kind
                : `${choice.kind} · ${choice.private ? t("内网") : t("公网")}`;
          return (
            <label key={`${choice.jump.server}:${choice.jump.ssh ?? ""}`} class={`ph-opt ${on ? "on" : ""}`}>
              <input type="radio" name="pjump" checked={on} onChange={() => pick(choice)} />
              <span class="ph-main">
                <b>{choice.name}</b>
                <small>{choice.address ? choice.address.shown : choice.destination}</small>
              </span>
              <small class="ph-tag">{tag}</small>
            </label>
          );
        })}
      </div>
      <div class="ph-check">
        {check === undefined ? (
          <small>
            <i class="spin" />
            {t("正在检查…")}
          </small>
        ) : check?.ok && check.user ? (
          <small class="ok">
            <Icon name="check" />
            {tf("检查通过 · 账户 {user}", { user: check.user })}
          </small>
        ) : check && !check.ok ? (
          <small class="bad">{check.why}</small>
        ) : null}
      </div>
      {picked && (
        <>
          <label class="ph-lab">{t("手机连接的地址")}</label>
          <input class="field" value={typed} placeholder={t("公网地址:端口")} onInput={(event) => setTyped(event.currentTarget.value)} />
          {!typedOk ? (
            <small class="bad">{t("地址须为 主机:端口")}</small>
          ) : typedPrivate ? (
            <small class="bad">{t("手机在外网无法连接此地址")}</small>
          ) : pickedPrivate && text === "" ? (
            <small class="mut">{t("内网主机：请填写端口转发后的公网地址")}</small>
          ) : null}
          {picked.ssh && check?.ok && check.user === "root" && <small class="mut">{t("手机公钥仅可转发。建议使用专用账户，不用 root。")}</small>}
        </>
      )}
      <div class="dbtns">
        {!props.inAdd && (
          <button class="btn lft" onClick={() => go("/ssh/new")}>
            {t("添加 SSH 主机…")}
          </button>
        )}
        {current && (
          <button
            class="btn lft"
            onClick={() => {
              saveJump(null);
              props.onClose();
            }}
          >
            {t("移除跳板机")}
          </button>
        )}
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={!ok} onClick={save}>
          {t("保存")}
        </button>
      </div>
    </Dialog>
  );
}

// ---------- 添加手机 ----------

/** 发出去的一张临时密钥：这台的、名单里的跳板机的（它们自己记进度）。 */
interface Issued {
  name: string;
  /** 跳板机上的 */
  jump: boolean;
  via: string | null;
  id: string;
  phase: PairState["phase"];
  reason?: string;
  /** 最近一次读到的（手机交了公钥时带名字、公钥、确认码） */
  state?: PairState;
}

/** 发在远程页的主机（跳板机）上的：它不装常驻进程，进度这边记。`allowed` 是正在写手机的公钥。 */
interface SshIssued {
  jumper: Jumper;
  id: string;
  forward: string[];
  phase: PairState["phase"];
  reason?: string;
}

type Stage =
  | { kind: "select" }
  | { kind: "making" }
  | { kind: "qr" }
  | { kind: "expired" }
  | { kind: "confirm"; name: string; key: string; code: string }
  | { kind: "finish" }
  | { kind: "done" };

/** 二维码多大：每格取整到屏幕像素（格子大小不一，相机容易认错），约 300 像素。 */
function qrSide(size: number): { width: string; height: string } {
  const ratio = window.devicePixelRatio || 1;
  const cell = Math.max(2, Math.floor((Math.min(300, window.innerWidth * 0.8) * ratio) / (size + 8)));
  const side = `${(cell * (size + 8)) / ratio}px`;
  return { width: side, height: side };
}

/** 随机的十六进制，`n` 个字。 */
function hex(n: number): string {
  return [...crypto.getRandomValues(new Uint8Array(Math.ceil(n / 2)))].map((byte) => byte.toString(16).padStart(2, "0")).join("").slice(0, n);
}

/** 浏览器生成一对 ed25519：`k` 是二维码里的私钥，`public` 是一行公钥。 */
async function tempKey(): Promise<{ k: string; public: string }> {
  let seed: Uint8Array;
  let raw: Uint8Array;
  if (!window.isSecureContext) throw new Error(t("此地址无法生成密钥，请改用 https 地址"));
  try {
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
    const pkcs8 = new Uint8Array(await crypto.subtle.exportKey("pkcs8", pair.privateKey));
    raw = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
    // PKCS#8 的 ed25519 私钥：最后 32 字节是种子
    seed = pkcs8.slice(pkcs8.length - 32);
  } catch {
    throw new Error(t("此浏览器无法生成密钥，请换用新版 Chrome、Edge、Firefox 或 Safari"));
  }
  const check = crypto.getRandomValues(new Uint32Array(1))[0];
  const key = JSON.parse(pair_temp_key(seed, raw, check)) as { k: string; public: string } | null;
  seed.fill(0);
  if (!key) throw new Error(t("此浏览器无法生成密钥，请换用新版 Chrome、Edge、Firefox 或 Safari"));
  return key;
}

function AddPhone(props: { onClose: () => void }) {
  void tick.value;
  const me = hostName();
  // 名单里指向这台自己的不算；停用了的手机上也不列
  const self = handshake()?.machine;
  const others = servers.value.filter((server) => !self || server.machine !== self);
  const jumpSetting = savedJump();
  const jumper = jumperOf(jumpSetting);
  const [home, setHome] = useState<HomeCheck>(RUNNING);
  const [jumpCheck, setJumpCheck] = useState<{ ok: true; user: string } | { ok: false; why: string } | undefined>(undefined);
  /** 跳板机的地址（手机连它用的） */
  const [jumpAddress, setJumpAddress] = useState<Address | null>(null);
  const [round, setRound] = useState(0);
  const [stage, setStage] = useState<Stage>({ kind: "select" });
  const [error, setError] = useState("");
  const [qr, setQr] = useState<{ size: number; path: string } | null>(null);
  const [expires, setExpires] = useState(0);
  const [, setNow] = useState(0);
  const [sub, setSub] = useState<"address" | "jump" | null>(null);
  // 跟着进度改的（轮询里读最新的）
  const issued = useRef<Issued[]>([]);
  const ssh = useRef<SshIssued | null>(null);
  const allowed = useRef<string | null>(null);
  const phone = useRef("");
  const stageRef = useRef(stage);
  stageRef.current = stage;

  // 检查跳板机，再检查这台（内网地址经跳板机试连）
  useEffect(() => {
    let alive = true;
    setHome(RUNNING);
    setJumpCheck(undefined);
    setError("");
    void (async () => {
      let usable: Jumper | null = null;
      if (jumper) {
        const configured = jumpSetting?.address ? parseAddress(jumpSetting.address) : null;
        const resolved = configured ? null : (await resolveAll([jumper.destination]).catch(() => [null]))[0];
        const result = await checkJump(jumper);
        if (!alive) return;
        setJumpAddress(configured ?? (resolved ? addressOf(resolved.host, resolved.port) : null));
        setJumpCheck(result);
        if (result.ok) usable = jumper;
      }
      const checked = await checkHome(usable);
      if (alive) setHome(checked);
    })();
    return () => {
      alive = false;
    };
  }, [round]);

  const jumpReady = Boolean(jumper && jumpCheck?.ok && jumpAddress);

  /** 收尾：作废还没登记好的临时密钥（正在写手机公钥的 SSH 跳板机不动：两边同时改会互相盖掉）。 */
  const closing = () => {
    for (const one of issued.current) {
      if (one.phase !== "done") void wire(one.via).then((conn) => conn.call("pair.cancel", { id: one.id })).catch(() => undefined);
    }
    issued.current = [];
    const left = ssh.current;
    if (left && (left.phase === "waiting" || left.phase === "failed")) void jumpCall.cancel(left.jumper, left.id).catch(() => undefined);
    ssh.current = null;
  };
  const close = () => {
    closing();
    props.onClose();
  };
  useEffect(() => () => closing(), []);

  /** 「生成二维码」：在这台（和跳板机）上登记临时密钥，拼出二维码。 */
  const generate = async () => {
    const address = home.address;
    if (home.state !== "ok" || !address) return;
    setStage({ kind: "making" });
    setError("");
    const batch = hex(12);
    // 经跳板机：这台是内网地址，而且设了跳板机
    const viaJump = jumpReady && home.private ? jumper : null;
    const forward = [address.with_port];
    const made: Issued[] = [];
    let madeSsh: SshIssued | null = null;
    try {
      const key = await tempKey();
      const ticket = await startPair(await wire(null), { batch, key: key.public, forward: [], jump_only: false }).catch((err: unknown) => {
        throw new Error(`${me}：${reason(err)}`);
      });
      const hostKey = ticket.host_keys[0];
      made.push({ name: me, jump: false, via: null, id: ticket.id, phase: "waiting" });
      if (!hostKey) throw new Error(tf("无法读取 {name} 的主机公钥", { name: me }));
      const code: Record<string, unknown> = {
        v: 3,
        b: batch,
        k: key.k,
        h: [{ n: me, a: address.host, p: address.port, u: ticket.user, k: hostKey, t: ticket.id }],
        s: others.map((server) => server.name || server.destination),
      };
      if (viaJump && jumpAddress) {
        const start = { batch, key: key.public, forward, jump_only: true };
        const second = await jumpCall.start(viaJump, start).catch((err: unknown) => {
          throw new Error(tf("跳板机 {name}：{err}", { name: viaJump.name, err: reason(err) }));
        });
        const jumpKey = second.host_keys[0];
        // 远程页的主机：手机不在它上面交公钥（编号留空），允许时由这边写进去
        if (viaJump.ssh) madeSsh = { jumper: viaJump, id: second.id, forward, phase: "waiting" };
        else made.push({ name: viaJump.name, jump: true, via: viaJump.via, id: second.id, phase: "waiting" });
        if (!jumpKey) throw new Error(tf("无法读取 {name} 的主机公钥", { name: viaJump.name }));
        code.j = { n: viaJump.name, a: jumpAddress.host, p: jumpAddress.port, u: second.user, k: jumpKey, t: viaJump.ssh ? "" : second.id };
      }
      const image = JSON.parse(pair_qr(JSON.stringify(code))) as { size: number; path: string } | null;
      code.k = "";
      if (!image) throw new Error(t("二维码生成失败"));
      issued.current = made;
      ssh.current = madeSsh;
      allowed.current = null;
      setQr(image);
      setExpires(Date.now() + (TTL - 10) * 1000);
      setStage({ kind: "qr" });
    } catch (err) {
      issued.current = made;
      ssh.current = madeSsh;
      closing();
      setStage({ kind: "select" });
      setError(reason(err));
    }
  };

  // 每秒问一次这台（和名单里的跳板机）配对到哪一步了
  const polling = ["qr", "confirm", "finish"].includes(stage.kind);
  useEffect(() => {
    if (!polling) return;
    let alive = true;
    const timer = window.setInterval(() => void poll(), 1000);
    const poll = async () => {
      const vias = [...new Set(issued.current.map((one) => one.via))];
      for (const at of vias) {
        try {
          const list = await (await wire(at)).call<PairState[]>("pair.list", {});
          for (const one of issued.current.filter((item) => item.via === at)) {
            const state = list.find((item) => item.id === one.id);
            if (state) {
              one.phase = state.phase;
              one.reason = state.reason;
              one.state = state;
            }
          }
        } catch {
          // 下一秒再问
        }
      }
      if (alive) apply();
    };
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [polling]);

  /** 读到的进度：换上、该允许的允许。 */
  const apply = () => {
    const now = stageRef.current;
    // 手机交上了公钥：允许过的照它答（同一把允许，别的拒绝），还没问过的去核对确认码
    for (const one of issued.current) {
      const state = one.state;
      if (one.phase !== "asked" || !state) continue;
      if (allowed.current !== null) {
        const allow = allowed.current === state.key;
        void wire(one.via)
          .then((conn) => conn.call("pair.answer", { id: one.id, allow }))
          .catch(() => undefined);
      } else if (stageRef.current.kind === "qr") {
        // 点了「允许」以后还没答完（先往跳板机写公钥）：不再问一遍
        phone.current = state.name ?? "";
        const next: Stage = { kind: "confirm", name: state.name ?? "", key: state.key ?? "", code: state.code ?? "" };
        stageRef.current = next;
        setStage(next);
      }
    }
    if (now.kind === "qr" && Date.now() > expires) {
      closing();
      setStage({ kind: "expired" });
      return;
    }
    if (now.kind === "finish") {
      const phases = [...issued.current.map((one) => one.phase), ...(ssh.current ? [ssh.current.phase] : [])];
      if (phases.every((phase) => phase === "done")) setStage({ kind: "done" });
    }
    setNow(Date.now());
  };

  const answer = async (allow: boolean) => {
    if (stage.kind !== "confirm") return;
    if (!allow) {
      for (const one of issued.current) {
        if (one.phase === "asked") void wire(one.via).then((conn) => conn.call("pair.answer", { id: one.id, allow: false })).catch(() => undefined);
      }
      close();
      return;
    }
    const key = stage.key;
    setStage({ kind: "finish" });
    // 跳板机是远程页的主机：先写进手机的公钥再允许这台（手机随后经它试连）。没写成的经它连不上，直连的照常
    const pending = ssh.current;
    if (pending && pending.phase === "waiting") {
      pending.phase = "allowed";
      try {
        await (await wire(null)).call("ssh.pair.allow", { host: pending.jumper.ssh, id: pending.id, key, name: phone.current, forward: pending.forward });
        pending.phase = "done";
      } catch (err) {
        pending.phase = "failed";
        pending.reason = reason(err);
      }
    }
    allowed.current = key;
    apply();
  };

  const left = Math.max(0, Math.round((expires - Date.now()) / 1000));
  const titleText =
    stage.kind === "confirm"
      ? tf("允许 {name} 访问？", { name: stage.name })
      : stage.kind === "finish"
        ? tf("正在添加 {name}…", { name: phone.current })
        : stage.kind === "done"
          ? tf("已添加 {name}", { name: phone.current })
          : t("添加手机");
  const route = !home.private ? t("直连") : jumpReady && jumper ? tf("直连或经 {name}", { name: jumper.name }) : t("仅直连");

  /** 「手机可访问的主机」：这台一行，下面挂着经它连接的。 */
  const hostsCard = (status: boolean) => (
    <div class="ph-card ph-tree">
      <div class="ph-row">
        <Icon name="monitor" />
        <span class="ph-main">
          <span class="ph-line">
            <b>{me}</b>
            <small class="ph-acct" title={accountText(home) || savedAddress()}>
              {accountText(home) || savedAddress()}
            </small>
            {home.address && <small class="ph-tag">{route}</small>}
          </span>
          {status &&
            (home.state === "running" ? (
              <small>
                <i class="spin" />
                {t("正在检查…")}
              </small>
            ) : home.state === "bad" ? (
              <small class="bad">{home.why}</small>
            ) : (
              <small class="ok">
                <Icon name="check" />
                {passedText(home, jumpReady ? (jumper?.name ?? null) : null)}
              </small>
            ))}
        </span>
        {status &&
          (home.state === "bad" && !home.addressTrouble ? (
            <button class="btn" onClick={() => setRound((n) => n + 1)}>
              {t("重新检查")}
            </button>
          ) : (
            <button class="btn" onClick={() => setSub("address")}>
              {t("更改地址…")}
            </button>
          ))}
      </div>
      {others.map((server) => (
        <div key={server.id} class="ph-row sub">
          <Icon name="server" />
          <span class="ph-main">
            <b>{server.name || server.destination}</b>
            <small>{server.destination}</small>
          </span>
        </div>
      ))}
    </div>
  );

  const jumpRow = (
    <div class="ph-card">
      <div class="ph-row">
        <Icon name="server" />
        <span class="ph-main">
          <b>{jumper ? jumper.name : t("未设置")}</b>
          {!jumper ? (
            <small>{t("手机仅在与此主机同一网络时可连接")}</small>
          ) : jumpCheck === undefined ? (
            <small>
              <i class="spin" />
              {t("正在检查…")}
            </small>
          ) : jumpCheck.ok ? (
            <small>{`${jumpAddress?.shown ?? jumper.destination} · ${t("手机不在同一网络时经它连接")}`}</small>
          ) : (
            <small class="bad">{jumpCheck.why}</small>
          )}
        </span>
        <button class="btn" onClick={() => setSub("jump")}>
          {jumper ? t("更改…") : t("设置…")}
        </button>
      </div>
    </div>
  );

  let body;
  let buttons;
  switch (stage.kind) {
    case "select":
    case "making":
      body = (
        <>
          <div class="ph-secrow">
            <h4 class="ph-sec">{t("手机可访问的主机")}</h4>
            {others.length > 0 && <small>{t("其他主机经此主机连接")}</small>}
          </div>
          {hostsCard(true)}
          <h4 class="ph-sec">{t("跳板机")}</h4>
          {jumpRow}
          <p class="ph-warn">
            <Icon name="warn" />
            {t("二维码含临时密钥，10 分钟内有效。请勿截图、分享或投屏。")}
          </p>
          {error && <p class="bad">{error}</p>}
        </>
      );
      buttons = (
        <>
          <button class="btn" onClick={close}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={home.state !== "ok" || stage.kind === "making"} onClick={() => void generate()}>
            {stage.kind === "making" && <i class="spin" />}
            {t("生成二维码")}
          </button>
        </>
      );
      break;
    case "qr":
    case "expired": {
      const expired = stage.kind === "expired";
      body = (
        <div class="ph-qr">
          {qr && (
            <svg class={`ph-code ${expired ? "faded" : ""}`} style={qrSide(qr.size)} viewBox={`-4 -4 ${qr.size + 8} ${qr.size + 8}`} shape-rendering="crispEdges">
              <rect x="-4" y="-4" width={qr.size + 8} height={qr.size + 8} fill="#fff" />
              <path d={qr.path} fill="#000" />
            </svg>
          )}
          <div class="ph-info">
            <b>{t("用 Kuai 安卓版扫描")}</b>
            <small>{[me, ...others.map((server) => server.name || server.destination)].join(t("、"))}</small>
            {expired ? (
              <small class="bad">{t("已过 10 分钟，临时密钥已删除。")}</small>
            ) : (
              <>
                <span>{tf("{time} 后失效", { time: `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}` })}</span>
                <small>
                  <i class="spin" />
                  {t("正在等待手机…")}
                </small>
              </>
            )}
          </div>
        </div>
      );
      buttons = expired ? (
        <>
          <button class="btn" onClick={close}>
            {t("关闭")}
          </button>
          <button class="btn pri" onClick={() => void generate()}>
            {t("重新生成")}
          </button>
        </>
      ) : (
        <button class="btn" onClick={close}>
          {t("作废")}
        </button>
      );
      break;
    }
    case "confirm":
      body = (
        <>
          <div class="ph-confirm">
            <small>{t("确认码")}</small>
            <div class="ph-digits">
              {[...stage.code].map((digit, index) => (
                <span key={index}>{digit}</span>
              ))}
            </div>
            <small>{t("手机上应显示相同的确认码。")}</small>
          </div>
          {hostsCard(false)}
        </>
      );
      buttons = (
        <>
          <button class="btn" onClick={() => void answer(false)}>
            {t("拒绝")}
          </button>
          <button class="btn pri" onClick={() => void answer(true)}>
            {t("允许")}
          </button>
        </>
      );
      break;
    case "finish":
    case "done": {
      const steps = [
        ...issued.current.map((one) => ({
          what: one.jump ? tf("在跳板机 {jump} 上允许转发到 {name}", { jump: one.name, name: me }) : tf("在 {name} 上登记公钥", { name: me }),
          phase: one.phase,
          why: one.reason,
        })),
        ...(ssh.current
          ? [{ what: tf("在跳板机 {jump} 上允许转发到 {name}", { jump: ssh.current.jumper.name, name: me }), phase: ssh.current.phase, why: ssh.current.reason }]
          : []),
      ];
      body = (
        <>
          <div class="ph-steps">
            {steps.map((step, index) => (
              <div key={index} class="ph-step">
                {step.phase === "done" ? (
                  <Icon name="check" class="ok" />
                ) : step.phase === "failed" || step.phase === "denied" || step.phase === "expired" ? (
                  <Icon name="x" class="bad" />
                ) : (
                  <i class="spin" />
                )}
                <span>{step.what}</span>
                {step.phase === "failed" && step.why && <small class="bad">{step.why}</small>}
                {(step.phase === "denied" || step.phase === "expired") && <small class="bad">{t("手机未完成，或已过期")}</small>}
              </div>
            ))}
          </div>
          {stage.kind === "done" && <p class="mut">{t("试连结果显示在手机上。")}</p>}
        </>
      );
      buttons =
        stage.kind === "done" ? (
          <button class="btn pri" onClick={close}>
            {t("完成")}
          </button>
        ) : (
          <button class="btn" onClick={close}>
            {t("关闭")}
          </button>
        );
      break;
    }
  }

  if (sub === "address")
    return (
      <AddressDialog
        onClose={() => {
          setSub(null);
          setRound((n) => n + 1);
        }}
      />
    );
  if (sub === "jump")
    return (
      <JumpDialog
        inAdd
        onClose={() => {
          setSub(null);
          setRound((n) => n + 1);
        }}
      />
    );
  return (
    <Dialog title={titleText} onClose={close}>
      <div class="ph-add">{body}</div>
      <div class="dbtns">{buttons}</div>
    </Dialog>
  );
}
