// 远程页上插件自动列出的主机（主机来源，如 Tailscale）：列表顶上的一行、上次没更新成的原因、来源的设置、另存为我的
// 主机。来源在这台主机上定时列一次（见 kuaid 的 sources.rs），这里只看、请它马上再列。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { remote_source, remote_source_set } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FormRow, PluginForm, sourceOf, typedOf, type FormCell, type Typed, type Where } from "./PluginForm";
import { Pick, groupItems } from "./RemoteParts";
import * as S from "./sshState";
import { call, generation, link } from "./state";
import { attempt, autofocus, Cancel, Dialog, fail, menu, reason, type MenuEntry, useChanged } from "./ui";

/** 一个来源的样子（核心的 `HostSource`），原样交回去算 */
type Raw = { id: string } & Record<string, unknown>;

interface SourceView {
  form: { title: string; cells: FormCell[]; login: boolean; user: string; key: string };
  /** 「3 分钟前更新」；还没列成过是空的 */
  when: string;
  /** 上次没更新成的原因 */
  trouble: string;
}

const known = signal<Record<string, Raw>>({});
/** 正在请它再列的 */
const busy = signal<string[]>([]);
/** 开着的对话框 */
const asking = signal<{ kind: "settings" | "keep"; id: string } | null>(null);

function take(got: { sources: Raw[] }): void {
  known.value = { ...known.value, ...Object.fromEntries(got.sources.map((one) => [one.id, one])) };
}

/** 来源正在列：还没列过，或者刚请它再列。 */
export function listing(source: S.RemoteSource): boolean {
  return source.pending || busy.value.includes(source.id);
}

async function busily(id: string, work: () => Promise<{ sources: Raw[] }>): Promise<void> {
  busy.value = [...busy.value, id];
  try {
    take(await work());
  } finally {
    const at = busy.value.indexOf(id);
    busy.value = busy.value.filter((_, index) => index !== at);
  }
}

function refresh(id: string): void {
  if (busy.value.includes(id)) return;
  void attempt(() => busily(id, () => call("plugin.hosts.refresh", { hosts: id })));
}

/** 来源 `source` 的设置、什么时候更新的：看着的时候跟着变。 */
function useSource(source: S.RemoteSource): SourceView | null {
  const { id } = source;
  const live = link.value.phase === "live";
  const [beat, setBeat] = useState(0);
  // 名单变了（定时列的）、过了一分钟都再读一次
  const listed = JSON.stringify(source);
  useEffect(() => {
    if (live) void call<{ sources: Raw[] }>("plugin.hosts.get", { hosts: id }).then(take, () => undefined);
  }, [id, live, generation.value, listed, beat]);
  useEffect(() => {
    const timer = window.setInterval(() => setBeat((n) => n + 1), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  const raw = known.value[id];
  return raw ? (JSON.parse(remote_source(JSON.stringify(raw), Math.floor(Date.now() / 1000))) as SourceView) : null;
}

/** 什么时候更新的、立即更新、来源设置。 */
export function SourceTools(props: { source: S.RemoteSource }) {
  const { source } = props;
  const view = useSource(source);
  const now = listing(source);
  return (
    <>
      <span class="rwhen">
        {now && <i class="spin sm" />}
        {now ? t("正在更新…") : view?.when}
      </span>
      <button class="ib" title={t("立即更新")} disabled={now} onClick={() => refresh(source.id)}>
        <Icon name="rotate" />
      </button>
      <button class="ib" title={t("来源设置")} disabled={!view} onClick={() => (asking.value = { kind: "settings", id: source.id })}>
        <Icon name="gear" />
      </button>
    </>
  );
}

/** 上次没更新成：写原因，下面列着的是之前的。 */
export function SourceTrouble(props: { source: S.RemoteSource }) {
  const { source } = props;
  const view = useSource(source);
  if (!view?.trouble || listing(source)) return null;
  return (
    <div class="rban">
      <Icon name="triangleAlert" />
      <span>{view.trouble}</span>
      <button class="btn sm" onClick={() => refresh(source.id)}>
        {t("重试")}
      </button>
    </div>
  );
}

/** 「另存为我的主机…」。 */
export function keepAs(id: string): void {
  asking.value = { kind: "keep", id };
}

export function SourceDialogs() {
  const now = asking.value;
  if (!now) return null;
  const close = () => (asking.value = null);
  if (now.kind === "keep") return <Keep key={now.id} id={now.id} onClose={close} />;
  const raw = known.value[now.id];
  return raw ? <Settings key={now.id} raw={raw} onClose={close} /> : null;
}

/** 名单在另一台上的来源的设置（主机菜单、「管理此主机 → 连接」里开的）：先读一次。 */
export function SourceSettings(props: { id: string; where: Where; onClose: () => void; onSaved?: () => void }) {
  const [raw, setRaw] = useState<Raw | null>(null);
  useEffect(() => {
    void props.where.conn.call<{ sources: Raw[] }>("plugin.hosts.get", { hosts: props.id }).then(
      (got) => setRaw(got.sources.find((one) => one.id === props.id) ?? null),
      (err) => {
        fail(reason(err));
        props.onClose();
      },
    );
  }, []);
  return raw && <Settings raw={raw} where={props.where} onClose={props.onClose} onSaved={props.onSaved} />;
}

/** 来源的设置：插件要填的在前，用 SSH 连的再填默认的用户名、密钥。存下以后马上再列一次。 */
function Settings(props: { raw: Raw; where?: Where; onClose: () => void; onSaved?: () => void }) {
  const { where } = props;
  // 开着的时候定时又列了一次：照打开时的
  const [raw] = useState(props.raw);
  const [{ form }] = useState(() => JSON.parse(remote_source(JSON.stringify(raw), 0)) as SourceView);
  const [typed, setTyped] = useState<Typed>(() => typedOf(form.cells));
  const [user, setUser] = useState(form.user);
  const [key, setKey] = useState(form.key);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const changed = useChanged([typed, user, key]);
  const choices = S.formView("", "");
  const hints = S.hints("", "", "");
  const save = async () => {
    const got = JSON.parse(remote_source_set(JSON.stringify(raw), JSON.stringify(typed), user, key)) as { ok?: object; error?: string };
    if (!got.ok) return setError(got.error ?? "");
    setSaving(true);
    try {
      const ask = got.ok as Record<string, unknown>;
      await (where ? where.conn.call("plugin.hosts.configure", ask) : busily(raw.id, () => call("plugin.hosts.configure", ask)));
      props.onSaved?.();
      props.onClose();
    } catch (err) {
      setError(reason(err));
      setSaving(false);
    }
  };
  return (
    <Dialog title={form.title} onClose={props.onClose} width={520} closable={!saving} changed={changed}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (!saving) void save();
        }}
      >
        <PluginForm
          cells={form.cells}
          typed={typed}
          refs
          where={where}
          source={sourceOf("hosts", raw.id, raw.id)}
          onChange={(next) => {
            setTyped(next);
            setError("");
          }}
        />
        {form.login && choices && !where && (
          <div class="pfm rlogin">
            <FormRow label={t("默认用户名")}>
              <input class="field" aria-label={t("默认用户名")} placeholder={hints.user} value={user} onInput={(event) => setUser(event.currentTarget.value)} />
            </FormRow>
            <FormRow label={t("默认密钥")}>
              <button
                type="button"
                class="btn pickb"
                aria-label={t("默认密钥")}
                onClick={(event) =>
                  menu(
                    event.currentTarget,
                    [
                      { text: hints.key, on: key === "", run: () => setKey("") },
                      ...(choices.keys.length > 0 ? [{ sep: true } as MenuEntry] : []),
                      ...choices.keys.map((one): MenuEntry => ({ text: one.name, on: key === one.id, run: () => setKey(one.id) })),
                    ],
                    { min: 220 },
                  )
                }
              >
                <span class="tx">{choices.keys.find((one) => one.id === key)?.name ?? hints.key}</span>
                <Icon name="down" />
              </button>
            </FormRow>
          </div>
        )}
        {error && <p class="dbody plg-bad">{error}</p>}
        <div class="dbtns">
          <Cancel disabled={saving} />
          <button type="submit" class="btn pri" disabled={saving}>
            {saving && <i class="spin sm" />}
            {t("保存")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** 自动列出的一台另存一份：以后自己改，来源的变化不再跟着。 */
function Keep(props: { id: string; onClose: () => void }) {
  const head = S.headOf(props.id);
  const from = S.detail(props.id)?.source;
  const source = S.hostsView.value?.sources.find((one) => one.id === from);
  const [name, setName] = useState(head?.name ?? "");
  const [group, setGroup] = useState("");
  const groups = S.formView("", "")?.groups ?? [];
  if (!head) return null;
  const save = async () => {
    const made = await S.keepHost(props.id, name.trim(), group);
    if (!made) return;
    props.onClose();
    S.selectNode(group || "loose");
    S.picked.value = made;
  };
  return (
    <Dialog title={t("另存为我的主机")} onClose={props.onClose} width={440}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (name.trim()) void save();
        }}
      >
        <p class="dbody">
          {tf("将「{name}」另存一份，可修改名称、分组和登录方式。「{source}」中的变化不再同步到这一份。", { name: head.name, source: source?.name ?? "" })}
        </p>
        <label class="dfield">
          <span>{t("名称")}</span>
          <input class="field" ref={autofocus} value={name} onInput={(event) => setName(event.currentTarget.value)} />
        </label>
        <div class="dfield">
          <span>{t("分组")}</span>
          <Pick text={groups.find((one) => one.id === group)?.path ?? t("未分组")} size={{ min: 250, max: 360 }} items={() => groupItems(groups, group, setGroup)} />
        </div>
        <div class="dbtns">
          <button type="button" class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button type="submit" class="btn pri" disabled={!name.trim()}>
            {t("保存")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
