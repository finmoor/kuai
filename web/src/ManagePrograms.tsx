// 管理此主机 → AI 程序（同电脑版 fr-app/src/programs_page.rs）：各家装了哪个版本、能不能更新、登录了没有；
// 安装、更新、登录在临时目录开终端运行。主机有插件这项功能时多一列「提供方」，点开一行看四个组各由谁提供。
import { signal } from "@preact/signals";
import { Fragment } from "preact";
import { useEffect, useState } from "preact/hooks";
import { programs_view } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import { PresetIcon, type IconView } from "./ManagePresets";
import { loadPlugins, Pick, plugins, pointed } from "./plugins";
import { Btn, Card, Drop, Line, List, ListRow, Nothing, PrefPage, RefreshButton, Section, Words } from "./prefs";
import { showTerminal } from "./termPrefs";
import { call, can, core, generation, go, handshake, link, listed, listedKeys, open, see, termSize, tick, type Call } from "./state";
import { attempt, fail, reason, Switch } from "./ui";

interface LoginView {
  kind: "" | "yes" | "no";
  who: string;
}
interface Action {
  name: string;
  command: string;
}
interface HomeRow {
  dir: string;
  presets: string;
  exists: boolean;
  login: LoginView;
  sign_in?: Action;
}
interface ProgramRow {
  id: string;
  name: string;
  icon: IconView;
  version: string;
  latest?: string;
  login: LoginView;
  install?: Action;
  update?: Action;
  sign_in?: Action;
  homes: HomeRow[];
}
interface View {
  node: string;
  rows: ProgramRow[];
}
type Status = { view?: View; error?: string };

/** 读到的（切到别的分栏再回来先画上次的，同电脑版的页面留着）、在不在问。主机换了整页重开，不用按主机分。 */
const shown = signal<{ status: Status | null; loading: boolean }>({ status: null, loading: false });
/** 正在问的时候又要重问（回到这页、点刷新）：问完再问一遍 */
let again = false;
/** 这页看过：再回来时不用主机存着的，重新查（可能刚在终端里装完、登录完） */
let seen = false;

function load(refresh: boolean): void {
  if (link.value.phase !== "live") {
    shown.value = { status: { error: t("主机未连接") }, loading: false };
    return;
  }
  if (shown.value.loading) {
    again ||= refresh;
    return;
  }
  // 上次的报错不留着（刚打开时是「主机未连接」）
  const { status } = shown.value;
  shown.value = { status: status?.view ? status : null, loading: true };
  const [machine, windows] = [handshake()?.machine ?? "", handshake()?.os === "windows"];
  void call("programs.status", { refresh })
    .then(
      (got): Status => ({ view: JSON.parse(programs_view(JSON.stringify(got), machine, windows)) as View }),
      (err): Status => ({ error: reason(err) }),
    )
    .then((status) => {
      shown.value = { status, loading: false };
      if (again) {
        again = false;
        load(true);
      }
    });
}

async function run(program: string, action: Action): Promise<void> {
  const host = core();
  if (!host) return;
  try {
    const ask = JSON.parse(host.dir_ask("")) as Call;
    const dir = (await call<{ path: string }>(ask.method, ask.params)).path;
    const { cols, rows } = termSize();
    const what = JSON.parse(host.program_run(dir, program, action.name, action.command, await listedKeys(), cols, rows)) as Call;
    const id = await open(what);
    showTerminal(id);
    await listed(id);
    see(id);
    go(`/s/${encodeURIComponent(id)}`);
  } catch (err) {
    fail(reason(err));
  }
}

/** 「登录」那一格：账号、订阅；不知道是谁的写「已登录」，没登录的写「未登录」，问不出来的空着。 */
function Login(props: { login: LoginView }) {
  const { kind, who } = props.login;
  return <span class="ai-login">{kind === "no" ? t("未登录") : kind === "yes" ? who || t("已登录") : ""}</span>;
}

function Button(props: { program: string; action?: Action; text: string }) {
  const { action } = props;
  if (!action) return null;
  return (
    <Btn title={action.command} onClick={() => void run(props.program, action)}>
      {props.text}
    </Btn>
  );
}

/** 「额度」：开关、间隔，存在这台主机上（旧的常驻进程没有这个设置）。 */
function QuotaLine() {
  void tick.value;
  const host = core();
  if (!host || !can("quota_set") || link.value.phase !== "live") return null;
  const now = JSON.parse(host.quota_setting()) as { on: boolean; every: number; text: string; go_on: boolean; choices: [number, string][] };
  const apply = (ops: string) => void attempt(() => call("state.apply", { ops: JSON.parse(ops) as unknown[] }));
  const set = (on: boolean, every: number) => apply(host.set_quota(on, every));
  return (
    <Section title={t("额度")}>
      <Card>
        <Line title={t("定时查询用量")} note={t("Claude Code、Codex、Antigravity CLI 的订阅；查询不消耗额度，关闭后不显示额度。")}>
          <Drop text={now.text} disabled={!now.on} items={() => now.choices.map(([minutes, text]) => ({ text, on: minutes === now.every, run: () => set(true, minutes) }))} />
          <Switch small on={now.on} label={t("定时查询用量")} onChange={(on) => set(on, 0)} />
        </Line>
        {can("go_on") && (
          <Line title={t("额度重置后自动继续")} note={t("会话因额度用完停下的，重置后自动发送“继续”；可在会话中单独开关。")}>
            <Switch small on={now.go_on} label={t("额度重置后自动继续")} onChange={(on) => apply(host.set_go_on(on))} />
          </Line>
        )}
      </Card>
    </Section>
  );
}

export function ProgramsSection() {
  const live = link.value.phase === "live";
  // 回到这一页、重连上：再问一遍（第一次看用主机存着的）
  useEffect(() => {
    load(seen);
    seen = true;
    void loadPlugins();
  }, [live, generation.value]);
  const { status, loading } = shown.value;
  const view = status?.view;
  // 「提供方」：主机有插件这项功能才有这一列
  const prov = can("plugins");
  const providers = plugins.value?.view?.providers ?? [];
  const [open, setOpen] = useState<string[]>(pointed.value ? [pointed.value.program] : []);
  useEffect(() => () => void (pointed.value = null), []);
  const point = pointed.value;
  return (
    <PrefPage title={t("AI 程序")} note={view?.node} side={<RefreshButton busy={loading} onClick={() => load(true)} />} back="/manage" wide class="ai">
      <List class={prov ? "prov" : ""}>
        {!status && <Nothing>{t("正在检查…")}</Nothing>}
        {status?.error && <Nothing>{status.error}</Nothing>}
        {view?.rows.map((row) => {
          const provider = providers.find((one) => one.program === row.id);
          const expands = prov && (provider?.groups.length ?? 0) > 0;
          const isOpen = expands && open.includes(row.id);
          const toggle = () => {
            pointed.value = null;
            setOpen(isOpen ? open.filter((one) => one !== row.id) : [...open, row.id]);
          };
          return (
            <Fragment key={row.id}>
              <ListRow onClick={expands ? toggle : undefined}>
                {prov && <span class="ai-caret">{expands && <Icon name={isOpen ? "down" : "right"} />}</span>}
                <PresetIcon icon={row.icon} />
                <Words title={row.name} small={!row.version ? t("未安装") : row.latest ? `${row.version} → ${row.latest}` : row.version} />
                <Login login={row.login} />
                {prov && (
                  <span class="ai-by">{provider?.choice ? <Pick program={row.id} group="" choice={provider.choice} /> : provider ? provider.text : t("仅终端")}</span>
                )}
                <span class="ai-act" onClick={(event) => event.stopPropagation()}>
                  <Button program={row.id} action={row.install} text={t("安装")} />
                  <Button program={row.id} action={row.update} text={t("更新")} />
                  <Button program={row.id} action={row.sign_in} text={t("登录…")} />
                </span>
              </ListRow>
              {isOpen &&
                provider?.groups.map((group) => (
                  <div key={`${row.id}:${group.group}`} class={`ai-grp ${point?.program === row.id && point.group === group.group ? "point" : ""}`}>
                    <span class="nm">{group.label}</span>
                    {group.by ? (
                      <span class="who" title={`${group.by} · ${group.why}`}>
                        {group.by} <i>{group.why}</i>
                      </span>
                    ) : (
                      <span class="who warn">{group.missing}</span>
                    )}
                    {group.choice && <Pick program={row.id} group={group.group} choice={group.choice} />}
                  </div>
                ))}
              {row.homes.map((home) => (
                <ListRow key={`${row.id}:${home.dir}`} class="ai-home">
                  <Words title={home.dir} small={home.presets} />
                  {home.exists ? <Login login={home.login} /> : <span class="ai-login">{t("目录不存在")}</span>}
                  {prov && <span class="ai-by" />}
                  <span class="ai-act">
                    <Button program={row.id} action={home.sign_in} text={t("登录…")} />
                  </span>
                </ListRow>
              ))}
            </Fragment>
          );
        })}
      </List>
      <p class="pf-lead after">{t("Qwen Code、CodeBuddy 等其他 AI 程序在「插件」中安装")}</p>
      <QuotaLine />
    </PrefPage>
  );
}
