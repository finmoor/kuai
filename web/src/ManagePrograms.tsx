// 管理此主机 → AI 程序（同电脑版 fr-app/src/programs_page.rs）：各家装了哪个版本、能不能更新、登录了没有；
// 安装、更新、登录在临时目录开终端运行。
import { signal } from "@preact/signals";
import { Fragment } from "preact";
import { useEffect } from "preact/hooks";
import { programs_view } from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t } from "./i18n";
import { PresetIcon, type IconView } from "./ManagePresets";
import { call, core, generation, go, handshake, link, listed, listedKeys, narrow, open, see, termSize, type Call } from "./state";
import { fail, reason } from "./ui";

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
  shown.value = { ...shown.value, loading: true };
  const windows = handshake()?.os === "windows";
  void call("programs.status", { refresh })
    .then(
      (got): Status => ({ view: JSON.parse(programs_view(JSON.stringify(got), windows)) as View }),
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
    await listed(id);
    see(id);
    go(`/s/${encodeURIComponent(id)}`);
  } catch (err) {
    fail(reason(err));
  }
}

/** 「登录」那一格（同电脑版 login_cell）：已登录（后面是账号、订阅）、未登录；不知道的空着。 */
function Login(props: { login: LoginView }) {
  if (props.login.kind === "no") return <span class="ai-no">{t("未登录")}</span>;
  if (props.login.kind !== "yes") return null;
  return (
    <span class="ai-login">
      <span class="ai-yes">
        <Icon name="check" />
        {t("已登录")}
      </span>
      {props.login.who && (
        <span class="ai-who" title={props.login.who}>
          {props.login.who}
        </span>
      )}
    </span>
  );
}

function Button(props: { program: string; action?: Action; text: string; icon?: string; pri?: boolean }) {
  if (!props.action) return null;
  const action = props.action;
  return (
    <button class={`btn sm ${props.pri ? "pri" : ""}`} title={action.command} onClick={() => void run(props.program, action)}>
      {props.icon && <Icon name={props.icon} />}
      {props.text}
    </button>
  );
}

export function ProgramsSection() {
  const live = link.value.phase === "live";
  // 回到这一页、重连上：再问一遍（第一次看用主机存着的）
  useEffect(() => {
    load(seen);
    seen = true;
  }, [live, generation.value]);
  const { status, loading } = shown.value;
  const view = status?.view;
  return (
    <div class="pg mpg mprog">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("AI 程序")}
        {view?.node && <small class="ai-node">{view.node}</small>}
        <span class="sp" />
        <button class="ib sm" title={t("刷新")} disabled={loading} onClick={() => load(true)}>
          <Icon name="refresh" />
        </button>
      </h2>
      <div class="tbl2 aitbl">
        <div class="trw h">
          <span class="pn">{t("程序")}</span>
          <span class="pv">{t("版本")}</span>
          <span class="pl">{t("登录")}</span>
          <span class="pa" />
        </div>
        {!status && <div class="ai-msg">{t("正在检查…")}</div>}
        {status?.error && <div class="ai-msg">{status.error}</div>}
        {view?.rows.map((row) => (
          <Fragment key={row.id}>
            <div class="trw">
              <span class="pn">
                <PresetIcon icon={row.icon} />
                <span class="tx">{row.name}</span>
              </span>
              <span class="pv">
                {!row.version ? (
                  <span class="mut">{t("未安装")}</span>
                ) : row.latest ? (
                  <span class="ai-ver">
                    {row.version}
                    <span class="mut">→</span>
                    <span class="warn">{row.latest}</span>
                  </span>
                ) : (
                  row.version
                )}
              </span>
              <span class="pl">
                <Login login={row.login} />
              </span>
              <span class="pa">
                <Button program={row.id} action={row.install} text={t("安装")} icon="dl" />
                <Button program={row.id} action={row.update} text={t("更新")} icon="dl" pri />
                <Button program={row.id} action={row.sign_in} text={t("登录…")} />
              </span>
            </div>
            {row.homes.map((home) => (
              <div key={`${row.id}:${home.dir}`} class="trw sub">
                <span class="pn" title={home.dir}>
                  {home.dir}
                </span>
                <span class="pv mut" title={home.presets}>
                  {home.presets}
                </span>
                <span class="pl">{home.exists ? <Login login={home.login} /> : <span class="mut">{t("目录不存在")}</span>}</span>
                <span class="pa">
                  <Button program={row.id} action={home.sign_in} text={t("登录…")} />
                </span>
              </div>
            ))}
          </Fragment>
        ))}
      </div>
    </div>
  );
}
